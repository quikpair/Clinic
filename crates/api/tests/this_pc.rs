//! Settings › This PC over the real routes, and a PC that was too long without ClinicFlow online.

mod common;

use clinicflow_store::{now_ms, repo::demo, sync};
use common::Web;
use serde_json::{Value, json};

/// These answers come without a "data" around them.
async fn ok(web: &Web, token: &str, path: &str, body: Option<Value>) -> Value {
    let (code, v) = web.call(token, path, body).await;
    assert_eq!(code, 200, "{path}: {v}");
    v
}

#[tokio::test]
async fn this_pc() {
    // Online there is no such page, nothing to restore and nobody to look for.
    let web = Web::start("online", "reception,billing").await;
    let owner = web.sign_in("owner@demo", demo::PASSWORD).await;
    assert_ne!(web.call(&owner, "/this-pc", None).await.0, 200);
    assert_ne!(web.call(&owner, "/this-pc/backup/now", Some(json!({}))).await.0, 200);
    assert_ne!(web.call("", "/nearby", None).await.0, 200);
    let r = web.http.post(format!("{}/api/setup/restore", web.at)).header("x-backup-password", "00").body("x").send().await.unwrap();
    assert!(!r.status().is_success());

    // On a PC, for the company admin only.
    let web = Web::start_pc("pc", "reception,billing").await;
    let (owner, nurse) = (web.sign_in("owner@demo", demo::PASSWORD).await, web.sign_in("nurse@demo", demo::PASSWORD).await);
    assert_eq!(web.call(&nurse, "/this-pc", None).await.0, 403);
    let v = ok(&web, &owner, "/this-pc", None).await;
    assert_eq!((&v["connected"], &v["network"], &v["backup"]["has_password"]), (&json!(false), &json!(false), &json!(false)));

    // Its own folder is made for it. The password never comes back.
    let plan = json!({"folder": v["own_folder"], "daily": true, "password": "long enough"});
    assert_eq!(web.call(&nurse, "/this-pc/backup", Some(plan.clone())).await.0, 403);
    assert!(!ok(&web, &owner, "/this-pc/backup", Some(plan)).await.to_string().contains("long enough"));
    let made = ok(&web, &owner, "/this-pc/backup/now", Some(json!({}))).await;
    let file = std::path::Path::new(v["own_folder"].as_str().unwrap()).join(made["last_file"].as_str().unwrap());
    assert!(file.exists());
    // This PC has a clinic, so nothing is restored over it.
    let r = web.http.post(format!("{}/api/setup/restore", web.at)).header("x-backup-password", hex::encode("long enough"));
    assert_eq!(r.body(std::fs::read(&file).unwrap()).send().await.unwrap().status(), 409);

    ok(&web, &owner, "/this-pc/network", Some(json!({"on": true}))).await;
    assert_eq!(ok(&web, &owner, "/this-pc", None).await["network"], true);

    // Connected, and 31 days without a round: everything shows, nothing changes, signing in and syncing still go.
    let new = || Some(json!({"name": "Asha Menon"}));
    assert_eq!(web.call(&owner, "/patients", new()).await.0, 200);
    sync::become_node(&web.db, "https://cloud.example", "S1", "sealed").await.unwrap();
    sync::set_state(&web.db, "last.ok_at", &(now_ms() - 31 * 86_400_000).to_string()).await.unwrap();
    let (code, v) = web.call(&owner, "/patients", new()).await;
    assert!(code == 403 && v["error"]["message"].as_str().unwrap().contains("ClinicFlow online"), "{code} {v}");
    assert_eq!(web.call(&owner, "/patients", None).await.0, 200);
    let again = web.sign_in("owner@demo", demo::PASSWORD).await;
    sync::set_state(&web.db, "last.ok_at", &now_ms().to_string()).await.unwrap();
    assert_eq!(web.call(&again, "/patients", new()).await.0, 200);
    // Connected PCs are backed up online.
    assert_ne!(web.call(&again, "/this-pc/backup/now", Some(json!({}))).await.0, 200);
}
