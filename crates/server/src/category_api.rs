//! Hides, blocks and deletes everything that a category covers, such as a sender or a file type.
//! Counting and deleting can take minutes, so both go on in the background.

use crate::api::{
    ApiError, ApiResult, AppState, evict_files, files_changed, invalid, json_ok, sync_policy,
};
use crate::automation::BlockCleanup;
use crate::failure_text::is_catalog_busy;
use crate::work::{self, Kind, Soon, Work};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use bindiggity_contracts::{ContractError, FileId, PolicyRuleId};
use bindiggity_engine::catalog::{
    CatalogReadRepository, CategoryDeleteRequest, StepLimit, UnfinishedDeletion,
};
use bindiggity_engine::policies::{CategoryPolicyRequest, CheckedCopies, PolicyEngine};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A request, and what the page calls the thing that it is about.
#[derive(Deserialize)]
pub(crate) struct Labelled<T> {
    label: Option<String>,
    #[serde(flatten)]
    request: T,
}

/// Saves the rules at once. Only the downloads of blocked files are deleted in the background,
/// and `work` in the answer is about that.
pub(crate) async fn apply_policy(
    State(s): State<Arc<AppState>>,
    Json(req): Json<Labelled<CategoryPolicyRequest>>,
) -> ApiResult {
    let Labelled { label, request } = req;
    let chosen = (request.delete_local_copies).filter(|_| request.action == "block");
    let cleanup = match chosen {
        None => Some(BlockCleanup::prepare(&s)?),
        Some(_) => None,
    };
    let result = PolicyEngine(&s.catalog).apply_category_policy(&request)?;
    sync_policy(&s)?;
    s.events.publish("policy_updated", json!(&result.meta));
    let mut answer = json!(result);
    if chosen == Some(true) {
        // These are all the copies that the automatic cleanup would delete, and older ones.
        let deletion = work::finish_soon(&s, Kind::DeleteBlockedCopies, label, move |s, work| {
            let copies = work.reading(|| PolicyEngine(&s.catalog).category_copies(&request))?;
            let copies = copies.iter().map(|copy| (copy.local_copy_id, copy.file_id));
            Ok(crate::automation::delete_blocked_copies(s, copies, work))
        });
        match deletion.await {
            Soon::Done(done) => {
                let done = done?;
                answer["deleted_copies"] = done["deleted_copies"].clone();
                answer["kept_copies"] = done["kept_copies"].clone();
            }
            Soon::Later(work) => answer["work"] = work,
        }
    } else if let Some(cleanup) = cleanup {
        cleanup.finish(&s).await;
    }
    Ok(json_ok(answer))
}

pub(crate) async fn plan_policy(
    State(s): State<Arc<AppState>>,
    Json(req): Json<Labelled<CategoryPolicyRequest>>,
) -> ApiResult {
    let Labelled { label, request } = req;
    work::run(
        &s,
        StatusCode::OK,
        Kind::CountBlock,
        label,
        move |s, work| {
            let plan = work.reading(|| PolicyEngine(&s.catalog).plan_category_policy(&request))?;
            Ok(json!(plan))
        },
    )
    .await
}

#[derive(Deserialize)]
pub(crate) struct RuleIds {
    rule_ids: Vec<PolicyRuleId>,
}

/// Takes back the rules that one action made.
pub(crate) async fn undo_policy(
    State(s): State<Arc<AppState>>,
    Json(req): Json<RuleIds>,
) -> ApiResult {
    let (deleted, meta) = PolicyEngine(&s.catalog).delete_rules(&req.rule_ids)?;
    sync_policy(&s)?;
    s.events.publish("policy_updated", json!(&meta));
    Ok(json_ok(json!({"deleted": deleted, "meta": meta})))
}

pub(crate) async fn plan_delete(
    State(s): State<Arc<AppState>>,
    Json(req): Json<Labelled<CategoryDeleteRequest>>,
) -> ApiResult {
    let Labelled { label, request } = req;
    work::run(
        &s,
        StatusCode::OK,
        Kind::CountDelete,
        label,
        move |s, work| {
            Ok(json!(work.reading(|| {
                s.catalog.plan_category_delete(&request)
            })?))
        },
    )
    .await
}

pub(crate) async fn delete(
    State(s): State<Arc<AppState>>,
    Json(req): Json<Labelled<CategoryDeleteRequest>>,
) -> ApiResult {
    let Labelled { label, request } = req;
    if request.confirmed != Some(true) {
        return Err(invalid("confirmation required").into());
    }
    let deletion = UnfinishedDeletion {
        up_to: s.catalog.newest_file()?,
        label: label.clone(),
        request,
    };
    let key = uuid::Uuid::new_v4().to_string();
    work::run(
        &s,
        StatusCode::OK,
        Kind::DeleteFiles,
        label,
        move |s, work| {
            s.catalog.note_deletion(&key, Some(&deletion))?;
            run_deletion(s, work, &key, &deletion)
        },
    )
    .await
}

/// Goes on with the deletions that the end of the application interrupted.
pub(crate) fn resume(s: &Arc<AppState>) {
    let pending = match s.catalog.unfinished_deletions() {
        Ok(pending) => pending,
        Err(err) => {
            tracing::warn!(error = %err, "unable to read the unfinished deletions");
            return;
        }
    };
    for (key, deletion) in pending {
        let label = deletion.label.clone();
        work::start_listed(s, Kind::DeleteFiles, label, move |s, work| {
            run_deletion(s, work, &key, &deletion)
        });
    }
}

fn run_deletion(
    s: &AppState,
    work: &Work,
    key: &str,
    deletion: &UnfinishedDeletion,
) -> Result<Value, ApiError> {
    let result = delete_files(s, work, &deletion.request, deletion.up_to);
    if s.jobs_runner.is_closing() {
        // The note stays, and the next start goes on.
        return Err(ApiError::Unavailable("the application ends"));
    }
    if let Err(err) = s.catalog.note_deletion(key, None) {
        tracing::warn!(error = %err, "unable to note the end of a deletion");
    }
    if let Err(err) = &result
        && !work.is_stopped()
    {
        tracing::warn!(error = %err, "a deletion ended early");
    }
    Ok(result?)
}

/// Deletes in short steps, so that crawls, downloads and clicks go on in between.
fn delete_files(
    s: &AppState,
    work: &Work,
    req: &CategoryDeleteRequest,
    up_to: FileId,
) -> Result<Value, ContractError> {
    const TELL_EVERY: Duration = Duration::from_secs(2);
    let block_rule_ids = s.catalog.block_with_deletion(req)?;
    if !block_rule_ids.is_empty() {
        sync_policy(s)?;
        let meta = s.catalog.current_publication_meta()?;
        s.events.publish("policy_updated", json!(meta));
    }
    let delete_copies = req.delete_local_copies == Some(true);
    let storage = s.media_coordinator.storage_root();
    let found = match work.reading(|| s.catalog.category_files(req, up_to)) {
        Err(_) if work.is_stopped() => {
            return Ok(
                json!({"stopped": true, "deleted_files": 0, "block_rule_ids": block_rule_ids}),
            );
        }
        found => found?,
    };
    let total = found.file_ids.len() as u64;
    let mut left = &found.file_ids[..];
    let mut skipped = found.skipped_protected_files;
    let (mut files, mut articles, mut sets) = (0, 0, 0);
    let mut failed_local_paths = Vec::new();
    let mut told = Instant::now();
    // A step holds up everything that is written, so it is kept to a fraction of a second.
    let mut limit = StepLimit {
        files: 1_000,
        articles: 5_000,
    };
    while !left.is_empty() && !work.is_stopped() {
        work.report(s, total - left.len() as u64, Some(total));
        let batch = s
            .catalog
            .category_delete_batch(left, delete_copies, limit)?;
        let (now, later) = left.split_at(batch.files);
        // Reading large downloads to their end takes minutes, and happens before the locks.
        let checked = match &storage {
            Some(root) => CheckedCopies::check(root, batch.copies, || work.is_stopped()),
            None => CheckedCopies::default(),
        };
        if work.is_stopped() {
            break;
        }
        let step = s.jobs_runner.delete_category_files(req, now, |copies| {
            if copies.is_empty() {
                return Ok(Vec::new());
            }
            let root =
                (storage.as_deref()).ok_or_else(|| invalid("private storage is not attached"))?;
            Ok(checked.unlink(root, copies))
        });
        let step = match step {
            Err(err) if is_catalog_busy(&err) => {
                // The catalog is being compacted. The rest goes afterwards.
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
            step => step?,
        };
        left = later;
        evict_files(s, &step.deleted_file_ids);
        files += step.deleted_files;
        articles += step.deleted_articles;
        sets += step.deleted_sets;
        skipped += step.skipped_protected_files;
        failed_local_paths.extend(step.failed_local_paths);
        match step.took.as_millis() {
            ..250 => {
                limit.files = (limit.files * 2).min(10_000);
                limit.articles = (limit.articles * 2).min(40_000);
            }
            1_000.. => {
                limit.files = (limit.files / 2).max(50);
                limit.articles = (limit.articles / 2).max(500);
            }
            _ => {}
        }
        if step.deleted_files > 0 && told.elapsed() >= TELL_EVERY {
            files_changed(s);
            s.events.publish("catalog_updated", json!(step.meta));
            told = Instant::now();
        }
        // The locks are not fair; give a waiting job or request its turn.
        std::thread::sleep(Duration::from_millis(5));
    }
    work.report(s, total - left.len() as u64, Some(total));
    s.jobs_runner.sweep_orphaned_stages();
    sync_policy(s)?;
    let meta = s.catalog.current_publication_meta()?;
    s.events.publish("catalog_updated", json!(meta));
    Ok(json!({
        "deleted_files": files, "deleted_articles": articles, "deleted_sets": sets,
        "skipped_protected_files": skipped, "failed_local_paths": failed_local_paths,
        "block_rule_ids": block_rule_ids, "meta": meta,
        "total_files": total, "stopped": !left.is_empty(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AuthManager, DeploymentMode, EventBus, MediaRegistry};
    use axum::extract::Path;
    use axum::response::Response;
    use bindiggity_engine::catalog::{SqliteCatalog, generate_synthetic_corpus as corpus};

    fn fixture() -> (Arc<AppState>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("bd-category-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let catalog = Arc::new(SqliteCatalog::open(&dir).unwrap());
        catalog
            .ensure_provider_group_epoch("Example", "news.example.com", 563, "alt.binaries.test")
            .unwrap();
        catalog.ingest_batch(&corpus(6, 3)).unwrap();
        let auth = AuthManager::new(DeploymentMode::WindowsLoopback {
            expected_host: "127.0.0.1:1".into(),
            expected_origin: "http://127.0.0.1:1".into(),
            bootstrap_nonce: crate::random_256bit_hex(),
        });
        let state = AppState::new(catalog, auth, EventBus::new(16), MediaRegistry::new()).unwrap();
        (state, dir)
    }

    fn photos() -> CategoryDeleteRequest {
        serde_json::from_value(json!({
            "scope": {"scope": "group", "value": "1"}, "confirmed": true,
            "predicates": [{"node":"leaf","value":
                {"op": "eq", "field": "content_type", "value": "photos"}}],
        }))
        .unwrap()
    }

    fn files(s: &AppState) -> u64 {
        s.catalog
            .plan_category_delete(&photos())
            .unwrap()
            .matching_files
    }

    async fn body(answer: Response) -> Value {
        let bytes = axum::body::to_bytes(answer.into_body(), 1 << 20).await;
        serde_json::from_slice(&bytes.unwrap()).unwrap()
    }

    /// The only work there is, once it has ended.
    async fn ended(s: &Arc<AppState>) -> Value {
        for _ in 0..1_000 {
            let list = body(work::list(State(s.clone())).await.ok().unwrap()).await;
            if list["work"][0]["state"] != "running" {
                return list["work"][0].clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the work does not end");
    }

    /// Begins a deletion that has to wait for other work, does something, and lets it go on.
    async fn meanwhile(s: &Arc<AppState>, action: impl AsyncFnOnce(String)) -> Value {
        s.works.answer_within(Duration::ZERO);
        let runner = s.jobs_runner.clone();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let (locked, is_locked) = std::sync::mpsc::channel();
        let other = std::thread::spawn(move || {
            let _claims = runner.lock_claims();
            locked.send(()).unwrap();
            let _ = released.recv();
        });
        is_locked.recv().unwrap();
        let request = Labelled {
            label: Some("Photos".into()),
            request: photos(),
        };
        let answer = delete(State(s.clone()), Json(request)).await.ok().unwrap();
        assert_eq!(answer.status(), StatusCode::ACCEPTED);
        let work = &body(answer).await["work"];
        assert_eq!(
            [&work["kind"], &work["label"], &work["state"]],
            ["delete_files", "Photos", "running"]
        );
        assert!(s.works.are_changing());
        action(work["id"].as_str().unwrap().into()).await;
        release.send(()).unwrap();
        other.join().unwrap();
        ended(s).await
    }

    #[tokio::test]
    async fn a_long_deletion_goes_on_after_its_answer() {
        let (s, dir) = fixture();
        let later = s.clone();
        let work = meanwhile(&s, async move |id| {
            while later.catalog.unfinished_deletions().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            // Only a stop ends it, so it cannot vanish from the list by mistake.
            assert!(work::dismiss(State(later), Path(id)).await.is_err());
        })
        .await;
        assert_eq!(work["state"], "done", "{work}");
        assert_eq!([&work["done"], &work["total"]], [3, 3]);
        assert_eq!(work["result"]["deleted_files"], 3);
        assert_eq!(files(&s), 0);
        assert!(s.catalog.unfinished_deletions().unwrap().is_empty());
        assert!(!s.works.are_changing());
        let id = Path(work["id"].as_str().unwrap().to_owned());
        assert!(work::dismiss(State(s.clone()), id).await.is_ok());
        let list = body(work::list(State(s.clone())).await.ok().unwrap()).await;
        assert_eq!(list["work"], json!([]));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_stop_leaves_the_rest_and_nothing_to_resume() {
        let (s, dir) = fixture();
        let later = s.clone();
        let work = meanwhile(&s, async move |id| {
            assert!(work::stop(State(later), Path(id)).await.is_ok());
        })
        .await;
        assert_eq!(work["state"], "stopped", "{work}");
        // The step that was waiting for its turn may still be done, and it is counted.
        let deleted = work["result"]["deleted_files"].as_u64().unwrap_or(0);
        assert_eq!(files(&s), 3 - deleted);
        assert!(s.catalog.unfinished_deletions().unwrap().is_empty());
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn an_interrupted_deletion_goes_on_after_the_next_start() {
        let (s, dir) = fixture();
        let deletion = UnfinishedDeletion {
            request: photos(),
            up_to: FileId(2),
            label: Some("Photos".into()),
        };
        s.catalog.note_deletion("a", Some(&deletion)).unwrap();
        resume(&s);
        let work = ended(&s).await;
        assert_eq!(work["state"], "done", "{work}");
        assert_eq!(files(&s), 1, "what arrived afterwards stays");
        assert!(s.catalog.unfinished_deletions().unwrap().is_empty());
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }
}
