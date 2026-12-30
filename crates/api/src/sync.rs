//! The clinic PC's side of sync (doc 03, D-10): reach the cloud over HTTPS and run sync rounds, every
//! [`EVERY`] seconds in the background and when staff press "Sync now".

use clinicflow_store::sync::{self, Applied, Link, PullBody, PullReply, PushBody, Report};
use clinicflow_store::{Db, Result, StoreError, Tenant, Tenants, now_ms};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::time::Duration;

pub const EVERY: u64 = 20;

const REMOVED: &str = "This PC is no longer connected (its access was removed). Connect it again.";

/// One round at a time on this computer (the background loop and "Sync now").
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub struct Http {
    client: reqwest::Client,
    base: String,
    token: String,
}

impl Http {
    pub fn new(cloud: &str, token: &str) -> Http {
        let client = reqwest::Client::builder().timeout(Duration::from_secs(120)).connect_timeout(Duration::from_secs(10)).build().unwrap_or_default();
        Http { client, base: cloud.trim_end_matches('/').to_owned(), token: token.to_owned() }
    }

    async fn post<T: DeserializeOwned>(&self, path: &str, body: &impl serde::Serialize) -> Result<T> {
        post_json(&self.client, &format!("{}/api{path}", self.base), Some(&self.token), body).await
    }
}

/// POST JSON to the cloud; its error message is passed on as is, a network failure as "cannot reach".
pub async fn post_json<T: DeserializeOwned>(client: &reqwest::Client, url: &str, token: Option<&str>, body: &impl serde::Serialize) -> Result<T> {
    let mut req = client.post(url).json(body);
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    let res =
        req.send().await.map_err(|_| StoreError::Remote("Cannot reach ClinicFlow online. Check the internet; work carries on here and syncs later.".into()))?;
    let status = res.status();
    let text = res.text().await.map_err(|_| StoreError::Remote("The connection to ClinicFlow online dropped".into()))?;
    if !status.is_success() {
        let msg = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v["error"]["message"].as_str().map(String::from))
            .unwrap_or_else(|| format!("ClinicFlow online answered {status}"));
        return Err(match status.as_u16() {
            401 => StoreError::Remote(REMOVED.into()),
            409 => StoreError::Conflict(msg),
            400..=499 => StoreError::Invalid(msg),
            _ => StoreError::Remote(msg),
        });
    }
    serde_json::from_str(&text).map_err(|_| StoreError::Remote("ClinicFlow online sent an answer this app does not understand. Update the app.".into()))
}

impl Http {
    fn file(&self, method: reqwest::Method, id: &str) -> reqwest::RequestBuilder {
        self.client.request(method, format!("{}/api/sync/files/{id}", self.base)).bearer_auth(&self.token)
    }

    /// A patient's file that is kept online.
    pub async fn get_file(&self, id: &str) -> Option<Vec<u8>> {
        let r = self.file(reqwest::Method::GET, id).send().await.ok()?.error_for_status().ok()?;
        Some(r.bytes().await.ok()?.to_vec())
    }

    async fn send_file(&self, id: &str, bytes: Vec<u8>) -> bool {
        self.file(reqwest::Method::POST, id).body(bytes).send().await.is_ok_and(|r| r.status().is_success())
    }
}

/// Files added on this PC go online after their rows, a few at each round. One that is lost here is left alone.
async fn send_files(files: &std::path::Path, db: &Db, link: &Http) -> Result<()> {
    for f in sync::files_to_send(db, 20).await? {
        if let Ok(bytes) = tokio::fs::read(files.join(&f.path)).await
            && !link.send_file(&f.id, bytes).await
        {
            break;
        }
    }
    Ok(())
}

impl Link for Http {
    async fn push(&self, b: &PushBody) -> Result<Applied> {
        self.post("/sync/push", b).await
    }
    async fn pull(&self, b: &PullBody) -> Result<PullReply> {
        self.post("/sync/pull", b).await
    }
    async fn mrn_block(&self) -> Result<(i64, i64)> {
        let v: Value = self.post("/sync/mrn-block", &json!({})).await?;
        match (v["first"].as_i64(), v["last"].as_i64()) {
            (Some(a), Some(b)) => Ok((a, b)),
            _ => Err(StoreError::Remote("No MRN block came back".into())),
        }
    }
}

/// This company's link to the cloud, if this database is a connected clinic PC.
pub async fn link(tenants: &Tenants, db: &Db) -> Result<Option<Http>> {
    let (Some(cloud), Some(sealed)) = (sync::state(db, "cloud.url").await?, sync::state(db, "node.token").await?) else { return Ok(None) };
    Ok(Some(Http::new(&cloud, &tenants.sealer().open(&sealed)?)))
}

/// One round for one company, with the outcome kept for the Cloud sync screen.
pub async fn run_once(tenants: &Tenants, t: &Tenant, db: &Db) -> Result<Option<Report>> {
    let Some(link) = link(tenants, db).await? else { return Ok(None) };
    let _one = ONE_AT_A_TIME.lock().await;
    match sync::round(db, &link).await {
        Ok(r) => {
            sync::set_state(db, "last.ok_at", &now_ms().to_string()).await?;
            sync::set_state(db, "last.error", "").await?;
            sync::set_state(db, "last.removed", "").await?;
            if let Some(l) = &r.licence
                && let Err(e) = clinicflow_store::licence::keep(db, &t.slug, l).await
            {
                tracing::warn!(error = %e, "licence not taken");
            }
            if let Some(m) = &r.modules
                && tenants.follow_modules(t, m).await?
            {
                tracing::info!(company = %t.slug, "modules changed online");
            }
            Ok(Some(r))
        }
        Err(e) => {
            let msg = match &e {
                StoreError::Remote(m) | StoreError::Conflict(m) | StoreError::Invalid(m) => m.clone(),
                _ => "Sync stopped on this PC. It tries again by itself.".into(),
            };
            if !matches!(e, StoreError::Remote(_)) {
                tracing::warn!(error = %e, "sync round failed");
            }
            if msg == REMOVED {
                sync::set_state(db, "last.removed", "1").await?;
            }
            sync::set_state(db, "last.error", &msg).await?;
            sync::set_state(db, "last.error_at", &now_ms().to_string()).await?;
            Err(e)
        }
    }
}

/// Background: every company on this computer that is connected to the cloud. `files`: where patients' files are.
pub async fn forever(tenants: Tenants, files: std::path::PathBuf) {
    loop {
        if let Ok(list) = tenants.all_active().await {
            for t in list {
                if let Ok(db) = tenants.db(&t).await
                    && let Ok(Some(_)) = run_once(&tenants, &t, &db).await
                    && let Ok(Some(link)) = link(&tenants, &db).await
                    && let Err(e) = send_files(&files, &db, &link).await
                {
                    tracing::warn!(error = %e, "files not sent");
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(EVERY)).await;
    }
}
