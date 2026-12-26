//! Removes newsgroups in the background. A huge one takes a while, so the request gets its answer
//! after a moment in any case, and a removal that the end of the application interrupted goes on
//! after the next start.

use crate::api::{
    ApiResult, AppState, evict_files, files_changed, invalid, json_ok, json_with_status, root,
};
use crate::worker::Removal;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use bindiggity_contracts::{ContractError, GroupId};
use bindiggity_engine::catalog::GroupRemovalDbOutcome;
use bindiggity_engine::jobs::group_crawl::GroupRemovalChoice;
use bindiggity_engine::jobs::schedule::ScheduleStore;
use bindiggity_engine::policies::CheckedCopies;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

/// How long a request waits for the end of the removal. A browser has few connections, and those
/// that wait keep it from asking for anything else.
const ANSWER_WITHIN: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 5_000 });

#[derive(Deserialize)]
pub(crate) struct RemoveGroupRequest {
    confirmed: bool,
    delete_local_copies: bool,
    #[serde(default)]
    override_protections: bool,
}

pub(crate) async fn remove_group(
    State(s): State<Arc<AppState>>,
    Path(id): Path<GroupId>,
    Json(req): Json<RemoveGroupRequest>,
) -> ApiResult {
    if !req.confirmed {
        return Err(invalid("confirmation required").into());
    }
    if req.delete_local_copies {
        root(&s)?;
    }
    let removal = (s.jobs_runner.begin_removal(id))
        .ok_or_else(|| invalid("this newsgroup is already being removed"))?;
    let choice = GroupRemovalChoice {
        delete_local_copies: req.delete_local_copies,
        override_protections: req.override_protections,
    };
    let state = s.clone();
    let task = tokio::task::spawn_blocking(move || run(&state, removal, choice));
    let Ok(done) = tokio::time::timeout(ANSWER_WITHIN, task).await else {
        return Ok(json_with_status(
            StatusCode::ACCEPTED,
            json!({ "removing": true }),
        ));
    };
    // This answer says what went wrong, so the list need not.
    s.jobs_runner.removal_errors().remove(&id);
    let outcome = done
        .map_err(|err| ContractError::Persistence(format!("group removal task failed: {err}")))??;
    Ok(json_ok(json!(outcome)))
}

fn run(
    s: &AppState,
    removal: Removal,
    choice: GroupRemovalChoice,
) -> Result<GroupRemovalDbOutcome, ContractError> {
    let id = removal.group_id();
    s.events.publish("groups_updated", json!({"group_id":id}));
    let store = ScheduleStore(&s.catalog);
    let result = store
        .note_removal(id, Some(choice))
        .and_then(|()| remove(s, id, choice));
    if result.is_err() && s.jobs_runner.is_closing() {
        // The note stays, and the next start goes on.
        return result;
    }
    let problem = match &result {
        Ok(outcome) if outcome.failed_local_paths.is_empty() => None,
        Ok(outcome) => Some(format!(
            "{} downloaded files could not be deleted, so the newsgroup is still here. Remove it again to try once more.",
            outcome.failed_local_paths.len()
        )),
        Err(err) => {
            tracing::warn!(group_id = %id, error = %err, "unable to remove a newsgroup");
            Some("It was not removed completely. Remove it again to go on.".into())
        }
    };
    if let Some(problem) = problem {
        s.jobs_runner.removal_errors().insert(id, problem);
    }
    if let Err(err) = store.note_removal(id, None) {
        tracing::warn!(group_id = %id, error = %err, "unable to note the end of a removal");
    }
    // Before the page hears of it and asks again.
    drop(removal);
    s.events.publish("groups_updated", json!({"group_id":id}));
    result
}

fn remove(
    s: &AppState,
    id: GroupId,
    choice: GroupRemovalChoice,
) -> Result<GroupRemovalDbOutcome, ContractError> {
    let evict = |ids: &[_]| evict_files(s, ids);
    let (files, articles, sets) = s.jobs_runner.remove_group_in_steps(id, evict)?;
    let storage = choice
        .delete_local_copies
        .then(|| {
            let root = s.media_coordinator.storage_root();
            root.ok_or_else(|| ContractError::Persistence("no folder for downloads".into()))
        })
        .transpose()?;
    // Reading many large files takes minutes, and everything would wait for it below.
    let storage = match &storage {
        Some(root) => {
            let copies = s.catalog.group_copies(id)?;
            let checked = CheckedCopies::check(root, copies, || s.jobs_runner.is_closing());
            if s.jobs_runner.is_closing() {
                return Err(ContractError::Persistence("the application ends".into()));
            }
            Some((root.as_ref(), checked))
        }
        None => None,
    };
    let mut outcome = {
        let _claims = s.jobs_runner.lock_claims();
        s.jobs_runner.remove_group(
            id,
            choice.override_protections,
            choice.override_protections || choice.delete_local_copies,
            storage,
        )?
    };
    evict(&outcome.deleted_file_ids);
    outcome.deleted_files += files;
    outcome.deleted_articles += articles;
    outcome.deleted_sets += sets;
    files_changed(s);
    s.events.publish("catalog_updated", json!(&outcome.meta));
    Ok(outcome)
}

/// Goes on with the removals that the end of the application interrupted.
pub(crate) fn resume(s: &Arc<AppState>) {
    let s = s.clone();
    tokio::task::spawn_blocking(move || {
        let pending = match ScheduleStore(&s.catalog).load_removals() {
            Ok(pending) => pending,
            Err(err) => {
                tracing::warn!(error = %err, "unable to read the unfinished removals");
                return;
            }
        };
        for (id, choice) in pending {
            let known = s.catalog.has_newsgroup(id);
            if let Err(err) = known {
                // The note stays, and the next start looks again.
                tracing::warn!(group_id = %id, error = %err, "unable to go on with a removal");
            } else if matches!(known, Ok(false)) {
                // It ended just before the application did.
                let _ = ScheduleStore(&s.catalog).note_removal(id, None);
            } else if let Some(removal) = s.jobs_runner.begin_removal(id) {
                // It has logged what went wrong, and the list shows it.
                let _ = run(&s, removal, choice);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AuthManager, DeploymentMode, EventBus, MediaRegistry};
    use bindiggity_engine::catalog::SqliteCatalog;

    fn fixture() -> (Arc<AppState>, GroupId, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("bd-removal-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let catalog = Arc::new(SqliteCatalog::open(&dir).unwrap());
        let (_, group, _) = catalog
            .ensure_provider_group_epoch("Example", "news.example.com", 563, "alt.binaries.test")
            .unwrap();
        let auth = AuthManager::new(DeploymentMode::WindowsLoopback {
            expected_host: "127.0.0.1:1".into(),
            expected_origin: "http://127.0.0.1:1".into(),
            bootstrap_nonce: crate::random_256bit_hex(),
        });
        let state = AppState::new(catalog, auth, EventBus::new(16), MediaRegistry::new()).unwrap();
        (state, group, dir)
    }

    async fn gone(s: &AppState) -> bool {
        for _ in 0..500 {
            let empty = s.catalog.list_newsgroups().unwrap().is_empty();
            let noted = ScheduleStore(&s.catalog).load_removals().unwrap();
            if empty && noted.is_empty() && s.jobs_runner.removing().is_empty() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    #[tokio::test]
    async fn a_long_removal_is_answered_before_its_end() {
        let (s, group, dir) = fixture();
        let request = || {
            let body = json!({"confirmed": true, "delete_local_copies": false});
            Json(serde_json::from_value(body).unwrap())
        };
        // Stands for a removal that has to wait for other work.
        let runner = s.jobs_runner.clone();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let (locked, is_locked) = std::sync::mpsc::channel();
        let other = std::thread::spawn(move || {
            let _claims = runner.lock_claims();
            locked.send(()).unwrap();
            let _ = released.recv();
        });
        is_locked.recv().unwrap();
        let answer = remove_group(State(s.clone()), Path(group), request()).await;
        assert!(answer.is_ok_and(|answer| answer.status() == StatusCode::ACCEPTED));
        assert!(s.jobs_runner.removing().contains(&group));
        let again = remove_group(State(s.clone()), Path(group), request()).await;
        assert!(again.is_err(), "one removal at a time");
        release.send(()).unwrap();
        other.join().unwrap();
        assert!(gone(&s).await);
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn an_interrupted_removal_goes_on_after_the_next_start() {
        let (s, group, dir) = fixture();
        let choice = GroupRemovalChoice {
            delete_local_copies: false,
            override_protections: false,
        };
        let store = ScheduleStore(&s.catalog);
        store.note_removal(group, Some(choice)).unwrap();
        // This one ended just before the application did.
        store.note_removal(GroupId(99), Some(choice)).unwrap();
        resume(&s);
        assert!(gone(&s).await);
        assert!(s.jobs_runner.removal_errors().is_empty());
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }
}
