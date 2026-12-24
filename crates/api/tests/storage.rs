//! Port step 9d: files go to the first storage account that takes them, wait out a failing one, respect the limit, fall
//! back to this server's disk, and are read back from wherever they went — against a small stand-in S3 server.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use clinicflow_api::AppState;
use clinicflow_api::storage::LOCAL;
use clinicflow_notify::whatsapp::WhatsApp;
use clinicflow_notify::{Config, FakeGraph};
use clinicflow_store::storage::{self, AccountIn};
use clinicflow_store::{Db, Sealer, Tenants};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Keeps files by path; accepts only the access key `good`; a bucket called `broken` always fails.
type Files = Arc<Mutex<HashMap<String, Vec<u8>>>>;

async fn s3(State(files): State<Files>, method: Method, uri: Uri, h: HeaderMap, body: Bytes) -> (StatusCode, Vec<u8>) {
    let auth = h.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
    let error = |code: &str| format!("<Error><Code>{code}</Code></Error>").into_bytes();
    if !auth.starts_with("AWS4-HMAC-SHA256 Credential=good/") || !h.contains_key("x-amz-date") || !h.contains_key("x-amz-content-sha256") {
        return (StatusCode::FORBIDDEN, error("InvalidAccessKeyId"));
    }
    let path = uri.path().to_owned();
    if path.starts_with("/broken/") {
        return (StatusCode::SERVICE_UNAVAILABLE, error("SlowDown"));
    }
    let mut f = files.lock().unwrap();
    match method {
        Method::PUT => {
            f.insert(path, body.to_vec());
            (StatusCode::OK, vec![])
        }
        Method::DELETE => {
            f.remove(&path);
            (StatusCode::NO_CONTENT, vec![])
        }
        _ => f.get(&path).map(|b| (StatusCode::OK, b.clone())).unwrap_or((StatusCode::NOT_FOUND, error("NoSuchKey"))),
    }
}

#[tokio::test]
async fn files_find_a_place() {
    let dir = std::env::temp_dir().join(format!("cf-files-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = |n: &'static str| clinicflow_store::testing::database_url(&dir, n);
    let control = Db::connect(&url("control").await.unwrap(), "cloud").await.unwrap();
    control.migrate_control().await.unwrap();
    let tenants = Tenants::new(control, Sealer::from_base64(&Sealer::generate_base64()).unwrap());
    tenants.create("alshifa", "Al Shifa", &url("alshifa").await.unwrap(), "booking", 1).await.unwrap();
    let t = tenants.by_slug("alshifa").await.unwrap();
    let app = AppState {
        whatsapp: WhatsApp::new(Config::fake(), Arc::new(FakeGraph::default()), tenants.clone()),
        payments: clinicflow_notify::pay::Payments::new(Arc::new(clinicflow_notify::pay::FakeGateway::default()), tenants.clone(), None),
        abdm: clinicflow_abdm::Abdm::new(Arc::new(clinicflow_abdm::Fake::default()), tenants.clone()),
        tenants: tenants.clone(),
        max_discount_pct: 20,
        ui_dir: None,
        first_run_setup: false,
        files_dir: dir.join("files"),
        links: Default::default(),
        tickets: Default::default(),
    };
    let files: Files = Default::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn({
        let router = axum::Router::new().fallback(s3).with_state(files.clone());
        async move { axum::serve(listener, router).await.unwrap() }
    });
    let account = |label: &str, bucket: &str, key: &str, priority: i64, cap: Option<i64>| AccountIn {
        tenant_id: None,
        label: label.into(),
        endpoint: endpoint.clone(),
        region: String::new(),
        bucket: bucket.into(),
        prefix: "cf".into(),
        key_id: key.into(),
        secret: "very-secret".into(),
        priority,
        cap_bytes: cap,
    };
    let (control, sealer) = (tenants.control(), tenants.sealer());

    // No accounts: this server's disk.
    let p = app.put_file(&t, "alshifa/1.pdf", b"one", "application/pdf").await.unwrap();
    assert_eq!(p.disk, LOCAL);
    assert_eq!(app.get_file(LOCAL, "alshifa/1.pdf").await.as_deref(), Some(&b"one"[..]));

    // Three accounts: the first always fails, the second is small, the third takes the rest.
    let broken = storage::save(control, sealer, None, &account("Broken", "broken", "good", 1, None), "a").await.unwrap();
    let small = storage::save(control, sealer, None, &account("Small", "small", "good", 2, Some(100)), "a").await.unwrap();
    let big = storage::save(control, sealer, None, &account("Big", "big", "good", 3, None), "a").await.unwrap();
    let list = storage::list(control).await.unwrap();
    assert!(list.iter().all(|a| a.secret_sealed != "very-secret"), "the secret is sealed");
    assert!(!serde_json::to_string(&list).unwrap().contains("secret"), "and never sent out");

    let p = app.put_file(&t, "alshifa/2 a.pdf", &[7; 60], "application/pdf").await.unwrap();
    assert_eq!(p.disk, small, "past the failing one");
    assert!(files.lock().unwrap().contains_key("/small/cf/alshifa/2%20a.pdf"));
    assert_eq!(app.get_file(&small, "alshifa/2 a.pdf").await, Some(vec![7; 60]));
    let b = storage::get(control, &broken).await.unwrap();
    assert!(b.failed_at.is_some() && b.last_error.unwrap().contains("SlowDown"));
    let p = app.put_file(&t, "alshifa/3.pdf", &[8; 60], "application/pdf").await.unwrap();
    assert_eq!(p.disk, big, "the small one would be over its limit");
    assert_eq!(storage::get(control, &small).await.unwrap().used_bytes, 60);

    // Taking a file back frees its space. An account with files keeps its place and cannot be removed.
    assert!(storage::remove(control, &small, "a").await.is_err());
    assert!(storage::save(control, sealer, Some(&small), &account("Small", "elsewhere", "good", 2, None), "a").await.is_err());
    app.drop_file(&small, "alshifa/2 a.pdf", 60).await;
    assert_eq!(storage::get(control, &small).await.unwrap().used_bytes, 0);
    assert!(app.get_file(&small, "alshifa/2 a.pdf").await.is_none());
    storage::remove(control, &small, "a").await.unwrap();

    // Test connection: right and wrong keys; an empty secret keeps the saved one.
    assert_eq!(app.test_storage(&big).await, Ok(()));
    assert!(!files.lock().unwrap().keys().any(|k| k.contains("connection-test")), "the test file is taken away");
    storage::save(control, sealer, Some(&big), &AccountIn { secret: String::new(), label: "Main".into(), ..account("", "big", "good", 1, None) }, "a")
        .await
        .unwrap();
    assert_eq!(app.test_storage(&big).await, Ok(()));
    let wrong = storage::save(control, sealer, None, &account("Wrong", "big", "bad", 5, None), "a").await.unwrap();
    assert!(app.test_storage(&wrong).await.unwrap_err().contains("refused the access key"));

    // Switched off: no new files, old ones still open.
    storage::switch(control, &big, false, "a").await.unwrap();
    storage::switch(control, &wrong, false, "a").await.unwrap();
    assert_eq!(app.put_file(&t, "alshifa/4.pdf", b"four", "application/pdf").await.unwrap().disk, LOCAL);
    assert_eq!(app.get_file(&big, "alshifa/3.pdf").await, Some(vec![8; 60]));

    // The provider is unreachable: the upload is still kept.
    storage::switch(control, &big, true, "a").await.unwrap();
    server.abort();
    let _ = server.await;
    assert_eq!(app.put_file(&t, "alshifa/5.pdf", b"five", "application/pdf").await.unwrap().disk, LOCAL);
    let _ = std::fs::remove_dir_all(dir);
}
