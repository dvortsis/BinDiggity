//! Removes newsgroups in the background. A huge one takes a while, and a removal that the end of
//! the application interrupted goes on after the next start. Meanwhile no list of newsgroups has
//! it, and the list of long work shows how far it is.

use crate::api::{
    ApiError, ApiResult, AppState, evict_files, files_changed, invalid, json_ok, root,
};
use crate::work::{self, Kind, Soon, Work};
use crate::worker::Removal;
use axum::Json;
use axum::extract::{Path, State};
use bindiggity_contracts::{ContractError, GroupId};
use bindiggity_engine::catalog::GroupRemovalDbOutcome;
use bindiggity_engine::jobs::group_crawl::GroupRemovalChoice;
use bindiggity_engine::jobs::schedule::ScheduleStore;
use bindiggity_engine::policies::CheckedCopies;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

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
    let (name, _) = s.catalog.group_epochs(id)?;
    let removal = (s.jobs_runner.begin_removal(id))
        .ok_or_else(|| invalid("this newsgroup is already being removed"))?;
    let choice = GroupRemovalChoice {
        delete_local_copies: req.delete_local_copies,
        override_protections: req.override_protections,
    };
    let job = move |s: &Arc<AppState>, work: &Work| Ok(json!(run(s, removal, choice, work)?));
    match work::finish_soon(&s, Kind::RemoveGroup, Some(name), job).await {
        Soon::Done(done) => {
            // This answer says what went wrong, so the list need not.
            s.jobs_runner.removal_errors().remove(&id);
            Ok(json_ok(done?))
        }
        Soon::Later(work) => Ok(work::accepted(work)),
    }
}

/// Refuses a newsgroup that is being removed, because the end of the removal would take away
/// what is changed now.
pub(crate) fn check_stays(s: &AppState, name: &str) -> Result<(), ApiError> {
    let removing = s.jobs_runner.removing().clone();
    for id in removing {
        // It may be gone by now.
        if (s.catalog.group_epochs(id)).is_ok_and(|(being_removed, _)| being_removed == name) {
            return Err(ApiError::Unavailable(
                "This newsgroup is still being removed. Add it again when that has ended.",
            ));
        }
    }
    Ok(())
}

fn run(
    s: &AppState,
    removal: Removal,
    choice: GroupRemovalChoice,
    work: &Work,
) -> Result<GroupRemovalDbOutcome, ContractError> {
    let id = removal.group_id();
    s.events.publish("groups_updated", json!({"group_id":id}));
    let store = ScheduleStore(&s.catalog);
    let result = store
        .note_removal(id, Some(choice))
        .and_then(|()| remove(s, id, choice, work));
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
        Err(_) if work.is_stopped() => {
            Some("Its removal was stopped. Remove it again to go on.".into())
        }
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
    work: &Work,
) -> Result<GroupRemovalDbOutcome, ContractError> {
    let evict = |ids: &[_]| evict_files(s, ids);
    let total = s.catalog.group_file_count(id)?;
    let mut done = 0;
    work.report(s, done, Some(total));
    let removed = |ids: &[_]| {
        evict(ids);
        done += ids.len() as u64;
        work.report(s, done.min(total), Some(total));
    };
    let is_stopped = || work.is_stopped();
    let (files, articles, sets) = (s.jobs_runner).remove_group_in_steps(id, removed, is_stopped)?;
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
            let ends = || s.jobs_runner.is_closing() || work.is_stopped();
            let checked = CheckedCopies::check(root, copies, ends);
            if ends() {
                return Err(ContractError::Persistence("the removal was stopped".into()));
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
    let pending = match ScheduleStore(&s.catalog).load_removals() {
        Ok(pending) => pending,
        Err(err) => {
            tracing::warn!(error = %err, "unable to read the unfinished removals");
            return;
        }
    };
    for (id, choice) in pending {
        let name = match s.catalog.has_newsgroup(id) {
            Ok(true) => s.catalog.group_epochs(id).map(|(name, _)| Some(name)),
            Ok(false) => Ok(None),
            Err(err) => Err(err),
        };
        match name {
            Ok(Some(name)) => {
                if let Some(removal) = s.jobs_runner.begin_removal(id) {
                    let job = move |s: &Arc<AppState>, work: &Work| {
                        Ok(json!(run(s, removal, choice, work)?))
                    };
                    work::start_listed(s, Kind::RemoveGroup, Some(name), job);
                }
            }
            // It ended just before the application did.
            Ok(None) => {
                let _ = ScheduleStore(&s.catalog).note_removal(id, None);
            }
            // The note stays, and the next start looks again.
            Err(err) => {
                tracing::warn!(group_id = %id, error = %err, "unable to go on with a removal");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AuthManager, DeploymentMode, EventBus, MediaRegistry};
    use axum::http::StatusCode;
    use bindiggity_engine::catalog::SqliteCatalog;
    use std::time::Duration;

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

    async fn body(answer: axum::response::Response) -> serde_json::Value {
        let bytes = axum::body::to_bytes(answer.into_body(), usize::MAX).await;
        serde_json::from_slice(&bytes.unwrap()).unwrap()
    }

    #[tokio::test]
    async fn a_newsgroup_leaves_every_list_as_soon_as_its_removal_begins() {
        let (s, group, dir) = fixture();
        let request = || {
            let body = json!({"confirmed": true, "delete_local_copies": false});
            Json(serde_json::from_value(body).unwrap())
        };
        let listed = async || {
            let answer = crate::api::groups_handler(State(s.clone())).await;
            body(answer.ok().unwrap()).await["groups"]
                .as_array()
                .unwrap()
                .len()
        };
        assert_eq!(listed().await, 1);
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
        s.works.answer_within(Duration::from_millis(100));
        let answer = remove_group(State(s.clone()), Path(group), request()).await;
        let answer = answer.ok().unwrap();
        assert_eq!(answer.status(), StatusCode::ACCEPTED);
        let work = &body(answer).await["work"];
        assert_eq!(work["kind"], "remove_group");
        assert_eq!(work["label"], "alt.binaries.test");
        assert_eq!(listed().await, 0);
        let again = remove_group(State(s.clone()), Path(group), request()).await;
        assert!(again.is_err(), "one removal at a time");
        assert!(check_stays(&s, "alt.binaries.test").is_err());
        assert!(check_stays(&s, "alt.binaries.example").is_ok());
        release.send(()).unwrap();
        other.join().unwrap();
        assert!(gone(&s).await);
        assert!(check_stays(&s, "alt.binaries.test").is_ok());
        assert!(s.works.have_ended(Duration::from_secs(10)).await);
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
        assert!(s.works.have_ended(Duration::from_secs(10)).await);
        assert!(s.jobs_runner.removal_errors().is_empty());
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }
}
