#[path = "support/phase6_http.rs"]
mod http;
#[path = "support/signed_in.rs"]
mod signed_in;
use bindiggity_contracts::FileId;
use bindiggity_engine::storage::{DestinationRoot, FilesystemIntentManager, locations::Role};
use serde_json::json;
use std::sync::Arc;
const URL: &str = "/api/v1/storage/locations";
#[tokio::test]
async fn authentication_csrf_and_desktop_capability() {
    let mut f = signed_in::fixture().await;
    let pick = format!("{URL}/pick");
    let pending = format!("{URL}/pending");
    let role = json!({"role":"cache"});
    let status = f.client.get(URL).await;
    assert_eq!(status.status, 200);
    assert_eq!(status.json()["can_edit"], false);
    assert!(f.client.post(&pick, role.clone()).await.status >= 400);
    assert!(
        f.client
            .post(&pending, json!({"role":"cache","action":"reset_default"}))
            .await
            .status
            >= 400
    );
    assert!(
        f.client
            .request("DELETE", &format!("{pending}/cache"), None, None)
            .await
            .status
            >= 400
    );
    struct Picker(std::path::PathBuf);
    impl bindiggity_server::storage_locations::StorageLocationService for Picker {
        fn pick(&self, _: Role) -> std::io::Result<Option<std::path::PathBuf>> {
            Ok(Some(self.0.clone()))
        }
    }
    f.state
        .attach_storage_locations(Arc::new(Picker(f.root.path().parent().unwrap().to_owned())));
    let token = f.client.post(&pick, role.clone()).await.json()["token"].clone();
    assert!(token.is_string());
    let request = json!({"role":"cache","token":token,"accept_different_volume":false,"accept_no_permissions":false});
    assert_eq!(
        f.client.post(&pending, request.clone()).await.json()["restart_required"],
        true
    );
    assert!(f.client.post(&pending, request).await.status >= 400);
    assert_eq!(
        f.client
            .request("DELETE", &format!("{pending}/cache"), None, None)
            .await
            .json()["restart_required"],
        false
    );
    f.client.csrf.clear();
    assert!(matches!(f.client.post(&pick, role).await.status, 401 | 403));
    f.client.cookie.clear();
    assert!(matches!(f.client.get(URL).await.status, 401 | 403));
}
#[tokio::test]
async fn separate_download_is_served_by_number() {
    let f = signed_in::fixture_after(|cat, root| {
        let p = root
            .preview_location(Role::Downloads, root.path().parent().unwrap())
            .unwrap();
        root.request_location(cat, Role::Downloads, Some(&p), false, false)
            .unwrap();
    })
    .await;
    let bytes = b"saved file";
    FilesystemIntentManager::new(&f.root, &f.state.catalog)
        .publish(
            FileId(1),
            DestinationRoot::Downloads,
            "photo.jpg",
            std::io::Cursor::new(bytes),
        )
        .unwrap();
    assert!(!f.root.path().join("downloads/photo.jpg").exists());
    assert_eq!(
        std::fs::read(f.root.downloads_path().join("photo.jpg")).unwrap(),
        bytes
    );
    let status = f
        .client
        .post("/api/v1/files/status", json!({"file_ids":["1"]}))
        .await;
    assert_eq!(status.status, 200);
    assert_eq!(status.json()["files"][0]["saved"]["local_copy_id"], "1");
    struct Opener(std::path::PathBuf);
    impl bindiggity_server::saved_files_api::FileOpener for Opener {
        fn open(&self, path: &std::path::Path) -> std::io::Result<()> {
            assert_eq!(path.canonicalize()?, self.0.canonicalize()?);
            Ok(())
        }
        fn show(&self, _: &std::path::Path) -> std::io::Result<()> {
            panic!("Expected an open action")
        }
    }
    f.state
        .attach_file_opener(Arc::new(Opener(f.root.downloads_path().join("photo.jpg"))));
    assert_eq!(
        f.client
            .post("/api/v1/downloads/1/open", json!({}))
            .await
            .status,
        200
    );
    let sent = f.client.get("/api/v1/downloads/1/content").await;
    assert_eq!(sent.status, 200);
    assert_eq!(sent.body, bytes);
}
