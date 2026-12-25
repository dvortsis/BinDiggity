//! The About page: which build is running, and the pages about BinDiggity on the web.
//!
//! The server only names these addresses. Nothing here contacts them.

use crate::api::{ApiResult, AppState, json_ok};
use axum::Router;
use axum::extract::State;
use axum::routing::get;
use serde::Serialize;
use serde_json::json;
use std::sync::Arc;

const SOURCE: &str = "https://github.com/dvortsis/BinDiggity";
const CHANGES: &str = "https://github.com/dvortsis/BinDiggity/commits/main";
const GUIDE: &str = "https://github.com/dvortsis/BinDiggity/blob/main/docs/INSTALL.md";
const ISSUES: &str = "https://github.com/dvortsis/BinDiggity/issues";
const LICENSE: &str = "https://github.com/dvortsis/BinDiggity/blob/main/LICENSE";
/// Where "Buy me a cup of coffee" leads, with a path after the host. The button appears as soon
/// as there is an address here.
const SUPPORT: Option<&str> = None;

/// The commit that the running program was built from. Programs with the same version number
/// differ in this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Build {
    /// 40 hexadecimal digits.
    pub commit: &'static str,
    /// When the commit was made, as ISO 8601 with an offset.
    pub committed_at: &'static str,
}

impl Build {
    /// What the build script recorded: the commit, a space and its time. Anything else counts
    /// as unknown.
    pub fn parse(recorded: &'static str) -> Option<Self> {
        let (commit, committed_at) = recorded.trim().split_once(' ')?;
        let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
        let time = |b: u8| b.is_ascii_digit() || b"-+:TZ".contains(&b);
        (commit.len() == 40
            && commit.bytes().all(hex)
            && committed_at.len() >= 20
            && committed_at.bytes().all(time))
        .then_some(Self {
            commit,
            committed_at,
        })
    }

    /// Short text for a terminal, such as `77ffd84, 2026-12-25`.
    pub fn summary(&self) -> String {
        format!("{}, {}", &self.commit[..7], &self.committed_at[..10])
    }
}

/// Whether the About page links to `uri`. The app window opens these in the web browser, and
/// no other address.
pub fn is_link(uri: &str) -> bool {
    [SOURCE, CHANGES, GUIDE, ISSUES, LICENSE].contains(&uri) || SUPPORT == Some(uri)
}

pub(crate) fn router() -> Router<Arc<AppState>> {
    Router::new().route("/api/v1/about", get(about))
}

async fn about(State(s): State<Arc<AppState>>) -> ApiResult {
    Ok(json_ok(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "build": s.build.get(),
        "system": format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        "links": {
            "source": SOURCE,
            "changes": CHANGES,
            "guide": GUIDE,
            "issues": ISSUES,
            "license": LICENSE,
            "support": SUPPORT,
        },
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_is_known_only_with_a_whole_commit_and_its_time() {
        let recorded = "77ffd84c0de77ffd84c0de77ffd84c0de77ffd84 2026-12-25T10:49:03+01:00";
        let build = Build::parse(recorded).unwrap();
        assert_eq!(build.summary(), "77ffd84, 2026-12-25");
        for unknown in [
            "",
            " ",
            "77ffd84 2026-12-25T10:49:03Z",
            "77ffd84c0de77ffd84c0de77ffd84c0de77ffd84",
            "77ffd84c0de77ffd84c0de77ffd84c0de77ffd84 today",
            "77ffd84c0de77ffd84c0de77ffd84c0de77ffd84 <2026-12-25T10:49:03Z>",
        ] {
            assert_eq!(Build::parse(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn links_are_the_exact_addresses_that_a_browser_reports() {
        for link in [SOURCE, CHANGES, GUIDE, ISSUES, LICENSE]
            .into_iter()
            .chain(SUPPORT)
        {
            assert!(is_link(link));
            // A browser adds a slash to an address without a path, which would not match.
            let rest = link.strip_prefix("https://").unwrap();
            assert!(rest.split_once('/').is_some(), "{link}");
            assert!(link.bytes().all(|b| b.is_ascii_graphic()), "{link}");
        }
        for other in [
            "",
            "https://github.com/",
            "https://github.com/dvortsis/BinDiggity/../other",
            "http://github.com/dvortsis/BinDiggity",
            "file:///C:/Windows/System32/cmd.exe",
        ] {
            assert!(!is_link(other), "{other}");
        }
    }
}
