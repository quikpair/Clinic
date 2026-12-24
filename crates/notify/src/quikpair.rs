//! WhatsApp through Quikpair (port step 15): the number is connected on Quikpair's site and the clinic pastes an API
//! key here. The key is kept where Meta's token is kept, marked with [`KEY`], so every place that sends picks the right
//! service by looking at it ([`WhatsApp::at`]).

use crate::graph::{GResult, Graph, GraphError, NumberDetails};
use crate::whatsapp::{Result, WaError, WhatsApp};
use async_trait::async_trait;
use clinicflow_domain::whatsapp::{self as rules, AccountNumber};
use clinicflow_store::repo::whatsapp::{self as wa, ConnectRow, Number};
use clinicflow_store::{Db, Tenant};
use serde_json::{Value, json};

/// Marks a kept token as a Quikpair key.
pub const KEY: &str = "quikpair:";
const EVENTS: [&str; 5] = ["message.received", "message.status", "message.echo", "template.status", "account.status"];

pub struct Quikpair {
    http: reqwest::Client,
    /// None on a server in test mode.
    base: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Account {
    pub phone_number_id: String,
    pub waba_id: String,
    pub details: NumberDetails,
}

fn stop(message: &str) -> GraphError {
    GraphError { status: 400, code: None, message: message.into(), permanent: true }
}

/// "cf_receipt|en": Quikpair knows a template by its name and language.
fn template_id(name: &str, language: &str) -> String {
    format!("{name}|{language}")
}

/// "2026-12-24T10:00:00Z" in seconds.
fn written(s: &str) -> Option<i64> {
    time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok().map(|t| t.unix_timestamp())
}

/// One part of a web address.
fn part(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

impl Quikpair {
    pub fn new(base: Option<&str>) -> Quikpair {
        let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(15)).user_agent("ClinicFlow/2").build().expect("http client");
        Quikpair { http, base: base.map(|b| b.trim_end_matches('/').to_owned()) }
    }

    async fn call(&self, key: &str, method: reqwest::Method, path: &str, body: Option<&Value>) -> GResult<Value> {
        let mut req = self.ask(key, method, path)?;
        if let Some(b) = body {
            req = req.json(b);
        }
        self.answer(req).await
    }

    fn ask(&self, key: &str, method: reqwest::Method, path: &str) -> GResult<reqwest::RequestBuilder> {
        let base = self.base.as_deref().ok_or_else(|| stop("This server is in test mode and does not reach Quikpair."))?;
        Ok(self.http.request(method, format!("{base}/{path}")).bearer_auth(key.strip_prefix(KEY).unwrap_or(key)).header("Accept", "application/json"))
    }

    /// Hand Quikpair a file: `field` of its answer names it from then on.
    async fn file(&self, key: &str, path: &str, name: &str, mime: &str, bytes: Vec<u8>, field: &str) -> GResult<String> {
        let part = reqwest::multipart::Part::bytes(bytes).file_name(name.to_owned()).mime_str(mime).map_err(|_| stop("This kind of file cannot be sent"))?;
        let form = reqwest::multipart::Form::new().part("file", part);
        let v = self.answer(self.ask(key, reqwest::Method::POST, path)?.multipart(form)).await?;
        v[field].as_str().filter(|s| !s.is_empty()).map(str::to_owned).ok_or_else(|| stop("Quikpair did not take the file"))
    }

    async fn answer(&self, req: reqwest::RequestBuilder) -> GResult<Value> {
        let res = req.send().await.map_err(|_| GraphError {
            status: 0,
            code: None,
            message: "Quikpair does not answer. Try again in a minute.".into(),
            permanent: false,
        })?;
        let status = res.status().as_u16();
        let v: Value = res.json().await.unwrap_or(Value::Null);
        if status < 400 {
            return Ok(v);
        }
        let said = v["error"]["message"]
            .as_str()
            .or_else(|| v["message"].as_str())
            .or_else(|| v["errors"].as_object().and_then(|e| e.values().next()).and_then(|e| e[0].as_str()))
            .filter(|m| !m.is_empty());
        let message = match (status, said) {
            (401, _) => "Quikpair does not know this API key. Make a new one in Quikpair and paste it here.".to_owned(),
            (_, Some(m)) => m.chars().take(400).collect(),
            _ => format!("Quikpair answered with error {status}"),
        };
        let busy = matches!(v["error"]["code"].as_str(), Some("rate_limited" | "meta_error" | "meta_unavailable")) || status == 429 || status >= 500;
        Err(GraphError { status, code: None, message, permanent: !busy })
    }

    async fn get(&self, key: &str, path: &str) -> GResult<Value> {
        self.call(key, reqwest::Method::GET, path, None).await
    }

    async fn post(&self, key: &str, path: &str, body: &Value) -> GResult<Value> {
        self.call(key, reqwest::Method::POST, path, Some(body)).await
    }

    async fn drop(&self, key: &str, path: &str) -> GResult<()> {
        match self.call(key, reqwest::Method::DELETE, path, None).await {
            Err(e) if e.status != 404 => Err(e),
            _ => Ok(()),
        }
    }

    /// The number behind a key.
    pub async fn account(&self, key: &str) -> GResult<Account> {
        let v = self.get(key, "account").await?;
        let text = |k: &str| match &v[k] {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        };
        let shown = text("display_phone_number").unwrap_or_default();
        let digits: String = shown.chars().filter(char::is_ascii_digit).collect();
        if digits.is_empty() {
            return Err(stop("No WhatsApp number is connected in Quikpair yet. Connect it there first."));
        }
        Ok(Account {
            phone_number_id: text("phone_number_id").unwrap_or_else(|| format!("qp{digits}")),
            waba_id: text("waba_id").unwrap_or_else(|| format!("qp{digits}")),
            details: NumberDetails { display_phone_number: shown, verified_name: text("verified_name"), quality_rating: text("quality_rating") },
        })
    }

    /// Have Quikpair send this number's news to `url`; one endpoint per address, so an earlier one is replaced.
    /// Returns its id and the secret Quikpair signs with.
    async fn listen(&self, key: &str, url: &str) -> GResult<(String, String)> {
        let old = self.get(key, "webhook-endpoints").await?;
        for e in old["data"].as_array().into_iter().flatten().filter(|e| e["url"].as_str() == Some(url)) {
            let id = e["id"].as_str().map(str::to_owned).unwrap_or_else(|| e["id"].to_string());
            self.stop_listening(key, &id).await?;
        }
        let v = self.post(key, "webhook-endpoints", &json!({"url": url, "events": EVENTS})).await?;
        let id = v["id"].as_str().map(str::to_owned).unwrap_or_else(|| v["id"].to_string());
        let secret = v["secret"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| stop("Quikpair gave no secret for its messages"))?;
        Ok((id, secret.to_owned()))
    }

    async fn stop_listening(&self, key: &str, id: &str) -> GResult<()> {
        self.drop(key, &format!("webhook-endpoints/{}", part(id))).await
    }
}

const THERE: &str = "This number is connected in Quikpair; change it there.";

#[async_trait]
impl Graph for Quikpair {
    fn name(&self) -> &'static str {
        "quikpair"
    }
    async fn exchange_code(&self, _code: &str) -> GResult<String> {
        Err(stop(THERE))
    }
    async fn subscribe_app(&self, _t: &str, _waba: &str, _url: Option<&str>, _verify: Option<&str>) -> GResult<()> {
        Err(stop(THERE))
    }
    async fn register_number(&self, _t: &str, _pn: &str, _pin: &str) -> GResult<()> {
        Err(stop(THERE))
    }
    async fn phone_number(&self, token: &str, _pn: &str) -> GResult<NumberDetails> {
        Ok(self.account(token).await?.details)
    }
    async fn phone_numbers(&self, _t: &str, _waba: &str) -> GResult<Vec<AccountNumber>> {
        Err(stop(THERE))
    }
    async fn request_sync(&self, _t: &str, _pn: &str, _type: &str) -> GResult<()> {
        Err(stop(THERE))
    }
    /// Quikpair takes Meta's message as it is.
    async fn send(&self, token: &str, _pn: &str, to: &str, message: &Value) -> GResult<String> {
        let mut body = message.clone();
        body["to"] = json!(to);
        let v = self.post(token, "messages", &body).await?;
        v["id"].as_str().map(str::to_owned).or_else(|| v["id"].as_i64().map(|n| n.to_string())).ok_or_else(|| stop("Quikpair gave no message number"))
    }
    async fn mark_read(&self, token: &str, _pn: &str, wamid: &str) -> GResult<()> {
        self.post(token, &format!("messages/{}/read", part(wamid)), &json!({"typing_indicator": false})).await.map(drop)
    }
    async fn upload(&self, token: &str, _pn: &str, name: &str, mime: &str, bytes: Vec<u8>) -> GResult<String> {
        self.file(token, "media", name, mime, bytes, "id").await
    }
    async fn templates(&self, token: &str, _waba: &str) -> GResult<Vec<Value>> {
        let v = self.get(token, "templates").await?;
        let rows = v["data"].as_array().cloned().unwrap_or_default();
        Ok(rows
            .into_iter()
            .filter(|r| r["name"].is_string())
            .map(|mut r| {
                let language = r["language"].as_str().unwrap_or("en").to_owned();
                r["id"] = json!(template_id(r["name"].as_str().unwrap_or_default(), &language));
                r["language"] = json!(language);
                r["status"] = json!(r["status"].as_str().unwrap_or("PENDING"));
                r
            })
            .collect())
    }
    async fn create_template(&self, token: &str, _waba: &str, template: &Value) -> GResult<()> {
        self.post(token, "templates", template).await.map(drop)
    }
    async fn edit_template(&self, token: &str, id: &str, change: &Value) -> GResult<()> {
        let (name, language) = id.split_once('|').unwrap_or((id, "en"));
        let mut body = change.clone();
        body["language"] = json!(language);
        self.call(token, reqwest::Method::PUT, &format!("templates/{}", part(name)), Some(&body)).await.map(drop)
    }
    async fn sample_file(&self, token: &str, name: &str, mime: &str, bytes: Vec<u8>) -> GResult<String> {
        self.file(token, "templates/media", name, mime, bytes, "handle").await
    }
    /// Quikpair holds the number's key and passes the opened form data on.
    async fn upload_flow_key(&self, _t: &str, _pn: &str, _pem: &str) -> GResult<()> {
        Ok(())
    }
    async fn create_flow(&self, token: &str, _waba: &str, name: &str, flow: &Value, endpoint: &str, secret: &str) -> GResult<(String, Vec<String>)> {
        let body = json!({"name": name, "categories": ["APPOINTMENT_BOOKING"], "flow_json": flow, "data_url": endpoint, "data_secret": secret});
        let v = self.post(token, "flows", &body).await?;
        let wrong = v["validation_errors"].as_array().into_iter().flatten().map(|e| {
            let said = e["message"].as_str().or_else(|| e.as_str()).unwrap_or("Not accepted");
            e["error"].as_str().map_or_else(|| said.to_owned(), |k| format!("{k}: {said}"))
        });
        Ok((v["meta_flow_id"].as_str().map(str::to_owned).or_else(|| v["meta_flow_id"].as_i64().map(|n| n.to_string())).unwrap_or_default(), wrong.collect()))
    }
    async fn deprecate_flow(&self, token: &str, id: &str) -> GResult<()> {
        self.post(token, &format!("flows/{}/deprecate", part(id)), &json!({})).await.map(drop)
    }
}

impl WhatsApp {
    /// Who carries messages for the number this token belongs to.
    pub(crate) fn at(&self, token: &str) -> &dyn Graph {
        if token.starts_with(KEY) { &*self.quikpair } else { &*self.graph }
    }

    fn quikpair_url(&self, phone_number_id: &str) -> Result<String> {
        let base =
            self.public_url().ok_or_else(|| WaError::Invalid("This server has no public address yet (PUBLIC_URL), so Quikpair cannot reach it.".into()))?;
        Ok(format!("{base}/webhooks/quikpair/{phone_number_id}"))
    }

    /// Connect the number behind a Quikpair key. A number connected directly before is switched over with its chats.
    pub async fn connect_quikpair(&self, tenant: &Tenant, key: &str) -> Result<Number> {
        if !tenant.has_module("whatsapp") {
            return Err(WaError::Forbidden("WhatsApp is not in this clinic's plan".into()));
        }
        let key = key.trim();
        if key.is_empty() || key.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(WaError::Invalid("Paste the API key from Quikpair".into()));
        }
        let token = format!("{KEY}{key}");
        let a = self.quikpair.account(&token).await?;
        let db = self.tenants.db(tenant).await?;
        let active: Vec<Number> = wa::numbers(&db).await?.into_iter().filter(|n| n.is_active == 1).collect();
        if active.iter().any(|n| n.waba_id == a.waba_id && n.phone_number_id != a.phone_number_id) {
            return Err(WaError::Conflict("Another number of the same WhatsApp account is in use here. Disconnect it first.".into()));
        }
        let known = active.iter().find(|n| n.phone_number_id == a.phone_number_id);
        if known.is_none() && active.len() as i64 >= tenant.whatsapp_numbers_limit {
            return Err(WaError::Limit(tenant.whatsapp_numbers_limit));
        }
        if self.tenants.wa_taken_elsewhere(&tenant.id, &a.phone_number_id, &a.waba_id).await? {
            return Err(WaError::Conflict("This WhatsApp number is already connected to another clinic".into()));
        }
        // Listening first: a number that can send but hears nothing would look connected and lose every reply.
        let (endpoint, secret) = self.quikpair.listen(&token, &self.quikpair_url(&a.phone_number_id)?).await?;
        let clinics: Vec<String> = crate::whatsapp::sqlx_clinics(&db).await?;
        let mut tx = db.begin().await?;
        let id = wa::save_connection(
            &mut tx,
            &ConnectRow {
                waba_id: &a.waba_id,
                business_id: None,
                token_sealed: self.tenants.sealer().seal(&token)?,
                provider: "quikpair",
                via: "quikpair",
                phone_number_id: &a.phone_number_id,
                display_phone_number: &a.details.display_phone_number,
                verified_name: a.details.verified_name.as_deref(),
                quality_rating: a.details.quality_rating.as_deref(),
                onboarding_type: known.map_or("new", |n| n.onboarding_type.as_str()),
                clinic_id: (clinics.len() == 1).then(|| clinics[0].clone()),
            },
        )
        .await?;
        wa::keep_webhook(&mut tx, &a.waba_id, Some((&endpoint, &self.tenants.sealer().seal(&secret)?))).await?;
        tx.commit().await?;
        self.tenants.wa_register(&tenant.id, &a.phone_number_id, &a.waba_id).await?;
        tracing::info!(tenant = %tenant.slug, phone_number_id = %a.phone_number_id, "whatsapp number connected through Quikpair");
        // Forms made at Meta directly cannot open once Quikpair holds the number's key: make them again.
        for f in clinicflow_store::repo::booking_steps::flows(&db, &id).await?.into_iter().filter(|f| f.status != "old") {
            clinicflow_store::repo::booking_steps::want_flow(&db, &id, &f.booking_form_version_id, true).await?;
        }
        if let Err(e) = self.check_templates(tenant).await {
            tracing::warn!(tenant = %tenant.slug, error = %e, "templates not checked");
        }
        Ok(wa::number_by_id(&db, &id).await?)
    }

    /// The number is not used here any more: Quikpair stops sending its news (it stays connected in Quikpair).
    pub(crate) async fn leave_quikpair(&self, db: &Db, n: &Number) -> Result<()> {
        let token = self.token(db, n).await?;
        let Some((endpoint, _)) = wa::webhook(db, &n.waba_id).await?.filter(|_| token.starts_with(KEY)) else { return Ok(()) };
        if let Err(e) = self.quikpair.stop_listening(&token, &endpoint).await {
            tracing::warn!(error = %e.message, "Quikpair still sends this number's news");
        }
        let mut tx = db.begin().await?;
        wa::keep_webhook(&mut tx, &n.waba_id, None).await?;
        tx.commit().await?;
        Ok(())
    }

    /// The clinic and number a Quikpair address belongs to.
    async fn quikpair_number(&self, phone_number_id: &str) -> Result<Option<(Tenant, Db, Number)>> {
        let Some(t) = self.tenants.wa_tenant(phone_number_id).await? else { return Ok(None) };
        let t = self.tenants.by_id(&t).await?;
        let db = self.tenants.db(&t).await?;
        let n = wa::number_by_pn(&db, phone_number_id).await?.filter(|n| n.is_active == 1);
        Ok(n.map(|n| (t, db, n)))
    }

    /// `POST /webhooks/quikpair/{number}`: news about one number, signed with the secret of its endpoint.
    pub async fn receive_quikpair(&self, phone_number_id: &str, body: &[u8], signature: &str) -> Result<usize> {
        let (t, db, n) = self.quikpair_number(phone_number_id).await?.ok_or(WaError::BadSignature)?;
        let (_, sealed) = wa::webhook(&db, &n.waba_id).await?.ok_or(WaError::BadSignature)?;
        let secret = self.tenants.sealer().open(&sealed)?;
        if !rules::verify_quikpair(&secret, body, signature, clinicflow_store::now_ms() / 1000) {
            return Err(WaError::BadSignature);
        }
        let v: Value = serde_json::from_slice(body).map_err(|_| WaError::Invalid("not JSON".into()))?;
        // Meta looked at a template: ask how they all stand at the next turn.
        if v["event"] == "template.status" && v["data"]["test"] != true {
            self.look_again(&format!("templates:{}", t.slug));
        }
        let Some(ev) = rules::parse_quikpair(&v, phone_number_id, written) else { return Ok(0) };
        let payload = serde_json::to_value(&ev).unwrap_or(Value::Null);
        Ok(wa::inbox_insert(&db, &ev.dedupe_key(), ev.kind(), &payload).await? as usize)
    }

    /// The secret Quikpair signs a form's questions with, made from this server's own form key and the address.
    pub(crate) async fn form_secret(&self, url: &str) -> Result<String> {
        Ok(crate::flow_crypto::secret_for(&crate::flow_crypto::key(&self.tenants).await?, url)?)
    }

    /// Where a number's booking form asks for its next screen, and the secret when Quikpair is in between.
    pub(crate) async fn form_address(&self, token: &str, n: &Number) -> Result<Option<(String, String)>> {
        if !token.starts_with(KEY) {
            return Ok(self.flow_endpoint().map(|u| (u, String::new())));
        }
        let url = format!("{}/flows", self.quikpair_url(&n.phone_number_id)?);
        let secret = self.form_secret(&url).await?;
        Ok(Some((url, secret)))
    }

    /// `POST /webhooks/quikpair/{number}/flows`: a form's question, already opened by Quikpair.
    /// None: not signed by Quikpair. An empty answer means the form is closed.
    pub async fn quikpair_form(&self, phone_number_id: &str, body: &[u8], signature: &str) -> Result<Option<Value>> {
        let Some((t, ..)) = self.quikpair_number(phone_number_id).await? else { return Ok(None) };
        let secret = self.form_secret(&format!("{}/flows", self.quikpair_url(phone_number_id)?)).await?;
        if !rules::verify_quikpair(&secret, body, signature, clinicflow_store::now_ms() / 1000) {
            return Ok(None);
        }
        let ask: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
        Ok(Some(self.form_answer(&ask, Some(&t.id)).await?.unwrap_or(Value::Null)))
    }
}
