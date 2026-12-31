//! Shared Usenet settings. PUT and Tier A restore serialize on the claim lock.
use crate::api::{ApiResult, AppState, json_ok};
use axum::{
    Json,
    extract::{Path, State},
};
use bindiggity_engine::qol::{self, UsenetQolSettings};
use serde_json::json;
use std::sync::{Arc, atomic::Ordering};

pub(crate) async fn get(State(s): State<Arc<AppState>>) -> ApiResult {
    Ok(json_ok(json!(*s.qol.read().unwrap())))
}

pub(crate) async fn put(
    State(s): State<Arc<AppState>>,
    Json(mut settings): Json<UsenetQolSettings>,
) -> ApiResult {
    let _claims = s.jobs_runner.lock_claims();
    if !settings.provider_routing.overrides.is_empty() {
        let valid: std::collections::HashSet<i64> = s
            .catalog
            .list_provider_endpoints()?
            .into_iter()
            .map(|p| p.endpoint_id.get())
            .collect();
        settings
            .provider_routing
            .overrides
            .retain(|id, _| valid.contains(id));
    }
    let saved = qol::save(&s.catalog, settings)?;
    let response = json_ok(json!(saved));
    install(&s, saved);
    Ok(response)
}

pub(crate) async fn put_queue_auto_clear(
    State(s): State<Arc<AppState>>,
    Path(queue): Path<String>,
    Json(rule): Json<bindiggity_engine::qol::QueueAutoClearRule>,
) -> ApiResult {
    if !matches!(queue.as_str(), "downloads" | "jobs") {
        return Err(crate::api::invalid("unknown auto-clear queue").into());
    }
    let _claims = s.jobs_runner.lock_claims();
    let mut settings = qol::load(&*s.catalog.checkout_reader()?)?;
    if queue == "downloads" {
        settings.queue_auto_clear.downloads = rule;
    } else {
        settings.queue_auto_clear.jobs = rule;
    }
    let saved = qol::save(&s.catalog, settings)?;
    install(&s, saved.clone());
    Ok(json_ok(json!(saved)))
}

pub(crate) fn install(s: &AppState, settings: UsenetQolSettings) {
    let mut cached = s.qol.write().unwrap();
    if cached.provider_routing != settings.provider_routing {
        s.media_coordinator
            .refresh_routing(&settings.provider_routing);
    }
    if cached.propagation_delay != settings.propagation_delay {
        s.jobs_runner.set_propagation(&settings.propagation_delay);
    }
    if cached.propagation_delay != settings.propagation_delay
        || cached.disk_and_io != settings.disk_and_io
    {
        s.scan_now.store(true, Ordering::Release);
        s.jobs_runner.notify();
    }
    *cached = settings;
    drop(cached);
    crate::automation::apply_queue_auto_clear(s, false);
}

#[tokio::test]
async fn queue_update_preserves_uncached_settings_and_the_other_rule() {
    use crate::{AuthManager, DeploymentMode, EventBus, MediaRegistry};
    let dir = std::env::temp_dir().join(format!("bd-rule-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let catalog = Arc::new(bindiggity_engine::catalog::SqliteCatalog::open(&dir).unwrap());
    let auth = AuthManager::new(DeploymentMode::WindowsLoopback {
        expected_host: "127.0.0.1:1".into(),
        expected_origin: "http://127.0.0.1:1".into(),
        bootstrap_nonce: crate::random_256bit_hex(),
    });
    let s = AppState::new(catalog, auth, EventBus::new(16), MediaRegistry::new()).unwrap();
    let mut settings = s.qol.read().unwrap().clone();
    settings.clutter_hygiene.enabled = true;
    settings.queue_auto_clear.downloads.include_failed = true;
    let mut expected = qol::save(&s.catalog, settings).unwrap();
    assert_ne!(*s.qol.read().unwrap(), expected);
    expected.queue_auto_clear.jobs.mode = qol::AutoClearMode::OnRestart;
    let update = |queue: &str| {
        put_queue_auto_clear(
            State(s.clone()),
            Path(queue.to_owned()),
            Json(expected.queue_auto_clear.jobs.clone()),
        )
    };
    assert!(update("invalid").await.is_err());
    assert!(update("jobs").await.is_ok());
    assert_eq!(
        qol::load(&s.catalog.checkout_reader().unwrap()).unwrap(),
        expected
    );
    assert_eq!(*s.qol.read().unwrap(), expected);
    drop(s);
    std::fs::remove_dir_all(dir).unwrap();
}
