//! Paying online through the clinic's own Razorpay account (today's RazorpayGateway, port step 9h): payment links and
//! UPI QR codes. Razorpay's webhook tells us at once; every open request is also asked about now and then, so a clinic
//! PC that no webhook can reach, or a lost webhook, still gets its money written down.

use async_trait::async_trait;
use clinicflow_store::repo::booking_steps as steps;
use clinicflow_store::repo::pay_online::{self as po, Ask, Begun, Request};
use clinicflow_store::{Db, Result, StoreError, Tenant, Tenants, plans};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Keys {
    pub id: String,
    pub secret: String,
}

#[derive(Debug, Clone)]
pub struct Made {
    pub external_id: String,
    pub url: Option<String>,
    pub image_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum State {
    Open,
    Paid {
        payment_id: String,
        amount: i64,
    },
    /// Expired or cancelled at the gateway.
    Closed,
}

#[async_trait]
pub trait Gateway: Send + Sync {
    /// No real money: the demo's stand-in.
    fn practice(&self) -> bool {
        false
    }
    /// Do these keys work?
    async fn check(&self, k: &Keys) -> Result<()>;
    /// `back`: where the patient returns to after paying a link.
    async fn make(&self, k: &Keys, a: &Ask, back: Option<&str>) -> Result<Made>;
    async fn state(&self, k: &Keys, kind: &str, external_id: &str) -> Result<State>;
    async fn cancel(&self, k: &Keys, kind: &str, external_id: &str) -> Result<()>;
}

pub struct Razorpay {
    http: reqwest::Client,
    base: String,
}

impl Razorpay {
    pub fn new(base: &str) -> Razorpay {
        let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(15)).user_agent("ClinicFlow/2").build().expect("http client");
        Razorpay { http, base: base.trim_end_matches('/').into() }
    }

    async fn call(&self, k: &Keys, path: &str, body: Option<Value>) -> Result<Value> {
        let url = format!("{}/{path}", self.base);
        let req = match body {
            Some(b) => self.http.post(url).json(&b),
            None => self.http.get(url),
        };
        // The error text never carries the address or the keys.
        let res = req.basic_auth(&k.id, Some(&k.secret)).send().await.map_err(|_| StoreError::Remote("Cannot reach Razorpay. Try again.".into()))?;
        let status = res.status().as_u16();
        let v: Value = res.json().await.unwrap_or(Value::Null);
        match status {
            200..=299 if v.is_object() => Ok(v),
            401 => Err(StoreError::Invalid("Razorpay refused these keys".into())),
            _ => {
                let why: String = v["error"]["description"].as_str().unwrap_or("no reason given").chars().take(200).collect();
                Err(StoreError::Remote(format!("Razorpay: {why}")))
            }
        }
    }
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::to_owned)
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// The payment that went through, among a link's or QR's payments.
fn captured<'a>(list: &'a Value, id: &str) -> Option<(&'a str, i64)> {
    list.as_array()?.iter().find(|p| p["status"] == "captured").and_then(|p| Some((p[id].as_str()?, p["amount"].as_i64()?)))
}

#[async_trait]
impl Gateway for Razorpay {
    async fn check(&self, k: &Keys) -> Result<()> {
        self.call(k, "payments?count=1", None).await.map(drop)
    }

    async fn make(&self, k: &Keys, a: &Ask, back: Option<&str>) -> Result<Made> {
        let ends = a.expires_at / 1000;
        if a.kind == "upi_qr" {
            let body = json!({
                "type": "upi_qr", "name": cut(&a.clinic, 60), "usage": "single_use", "fixed_amount": true, "payment_amount": a.amount,
                "description": cut(&a.description, 255), "close_by": ends, "notes": {"reference": a.request_id},
            });
            let v = self.call(k, "payments/qr_codes", Some(body)).await?;
            let external_id = text(&v["id"]).ok_or_else(|| StoreError::Remote("Razorpay sent no QR code".into()))?;
            return Ok(Made { external_id, url: None, image_url: text(&v["image_url"]) });
        }
        let mut body = json!({
            "amount": a.amount, "currency": "INR", "description": cut(&format!("{}, {}", a.description, a.clinic), 255), "reference_id": a.request_id,
            "expire_by": ends, "notify": {"sms": false, "email": false}, "reminder_enable": false, "notes": {"reference": a.request_id},
        });
        let mut who = Map::new();
        if let Some(n) = &a.patient {
            who.insert("name".into(), json!(n));
        }
        if let Some(p) = &a.phone {
            who.insert("contact".into(), json!(p));
        }
        if !who.is_empty() {
            body["customer"] = Value::Object(who);
        }
        if let Some(b) = back {
            body["callback_url"] = json!(b);
            body["callback_method"] = json!("get");
        }
        let v = self.call(k, "payment_links", Some(body)).await?;
        match (text(&v["id"]), text(&v["short_url"])) {
            (Some(external_id), Some(url)) => Ok(Made { external_id, url: Some(url), image_url: None }),
            _ => Err(StoreError::Remote("Razorpay sent no link".into())),
        }
    }

    async fn state(&self, k: &Keys, kind: &str, external_id: &str) -> Result<State> {
        if kind == "upi_qr" {
            let list = self.call(k, &format!("payments/qr_codes/{external_id}/payments"), None).await?;
            if let Some((id, amount)) = captured(&list["items"], "id") {
                return Ok(State::Paid { payment_id: id.into(), amount });
            }
            let v = self.call(k, &format!("payments/qr_codes/{external_id}"), None).await?;
            // Closed because it was paid: the payment shows up in the list a moment later.
            return Ok(if v["status"] == "closed" && v["close_reason"] != "paid" { State::Closed } else { State::Open });
        }
        let v = self.call(k, &format!("payment_links/{external_id}"), None).await?;
        Ok(match v["status"].as_str() {
            Some("paid") => match captured(&v["payments"], "payment_id") {
                Some((id, amount)) => State::Paid { payment_id: id.into(), amount },
                None => match v["amount_paid"].as_i64().filter(|a| *a > 0) {
                    Some(amount) => State::Paid { payment_id: external_id.into(), amount },
                    None => State::Open,
                },
            },
            Some("expired" | "cancelled") => State::Closed,
            _ => State::Open,
        })
    }

    async fn cancel(&self, k: &Keys, kind: &str, external_id: &str) -> Result<()> {
        let path = if kind == "upi_qr" { format!("payments/qr_codes/{external_id}/close") } else { format!("payment_links/{external_id}/cancel") };
        self.call(k, &path, Some(json!({}))).await.map(drop)
    }
}

/// The demo's and the tests' stand-in: nothing leaves this computer.
#[derive(Default)]
pub struct FakeGateway {
    paid: Mutex<HashMap<String, (String, i64)>>,
    closed: Mutex<Vec<String>>,
}

impl FakeGateway {
    pub fn pay(&self, external_id: &str, amount: i64) {
        self.paid.lock().unwrap().insert(external_id.into(), (format!("pay_{external_id}"), amount));
    }
    pub fn closed(&self) -> Vec<String> {
        self.closed.lock().unwrap().clone()
    }
}

#[async_trait]
impl Gateway for FakeGateway {
    fn practice(&self) -> bool {
        true
    }
    async fn check(&self, k: &Keys) -> Result<()> {
        if k.secret == "wrong" { Err(StoreError::Invalid("Razorpay refused these keys".into())) } else { Ok(()) }
    }
    async fn make(&self, _: &Keys, a: &Ask, _: Option<&str>) -> Result<Made> {
        let external_id = format!("practice_{}", a.request_id);
        let url = (a.kind == "link").then(|| format!("https://pay.example/{external_id}"));
        Ok(Made { external_id, url, image_url: None })
    }
    async fn state(&self, _: &Keys, _: &str, external_id: &str) -> Result<State> {
        if let Some((payment_id, amount)) = self.paid.lock().unwrap().get(external_id).cloned() {
            return Ok(State::Paid { payment_id, amount });
        }
        Ok(if self.closed.lock().unwrap().iter().any(|c| c == external_id) { State::Closed } else { State::Open })
    }
    async fn cancel(&self, _: &Keys, _: &str, external_id: &str) -> Result<()> {
        self.closed.lock().unwrap().push(external_id.into());
        Ok(())
    }
}

#[derive(Clone)]
pub struct Payments {
    gateway: Arc<dyn Gateway>,
    tenants: Tenants,
    public_url: Option<String>,
    /// ClinicFlow's own account, for the companies' plan bills.
    own: Option<Keys>,
}

impl Payments {
    pub fn new(gateway: Arc<dyn Gateway>, tenants: Tenants, public_url: Option<String>) -> Payments {
        Payments { gateway, tenants, public_url: public_url.map(|u| u.trim_end_matches('/').to_owned()), own: None }
    }

    pub fn with_own_keys(mut self, id: Option<String>, secret: Option<String>) -> Payments {
        self.own = id.zip(secret).map(|(id, secret)| Keys { id, secret });
        self
    }

    pub fn practice(&self) -> bool {
        self.gateway.practice()
    }

    /// Where Razorpay sends its webhooks for this company, when this server has a public address.
    pub fn webhook_url(&self, t: &Tenant) -> Option<String> {
        self.public_url.as_ref().map(|u| format!("{u}/webhooks/payments/razorpay/{}", t.slug))
    }

    async fn keys(&self, db: &Db) -> Result<Keys> {
        let a = po::account(db).await?.ok_or_else(|| StoreError::Invalid("Online payment is not set up yet (Settings, Online payment)".into()))?;
        Ok(Keys { id: a.key_id, secret: self.tenants.sealer().open(&a.secret_sealed)? })
    }

    pub async fn ready(&self, t: &Tenant, db: &Db) -> Result<bool> {
        Ok(t.has_module("billing") && po::account(db).await?.is_some())
    }

    /// Save the clinic's keys once Razorpay accepts them. An empty secret keeps the saved one for the same key id.
    pub async fn connect(&self, db: &Db, key_id: &str, secret: &str) -> Result<()> {
        let (id, secret) = (key_id.trim(), secret.trim());
        if !id.starts_with("rzp_") || id.len() > 100 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(StoreError::Invalid("The key id starts with rzp_test_ or rzp_live_".into()));
        }
        let old = po::account(db).await?;
        let secret = match (secret, old) {
            ("", Some(o)) if o.key_id == id => self.tenants.sealer().open(&o.secret_sealed)?,
            ("", _) => return Err(StoreError::Invalid("Enter the key secret".into())),
            (s, _) => s.to_owned(),
        };
        let k = Keys { id: id.into(), secret };
        self.gateway.check(&k).await?;
        po::save_account(db, id, &self.tenants.sealer().seal(&k.secret)?).await
    }

    /// A new webhook secret, shown to the administrator once.
    pub async fn webhook_secret(&self, db: &Db) -> Result<String> {
        let secret: String = (0..32).map(|_| char::from(b"abcdefghjkmnpqrstuvwxyz23456789"[rand::random::<u32>() as usize % 31])).collect();
        po::save_webhook(db, &self.tenants.sealer().seal(&secret)?).await?;
        Ok(secret)
    }

    /// Ask for the money due on these bills. `user_id`: None in the patient portal.
    pub async fn request(&self, t: &Tenant, db: &Db, bills: &[String], kind: &str, user_id: Option<&str>) -> Result<Request> {
        self.request_part(t, db, bills, kind, user_id, None).await
    }

    /// The money asked with a booking just made. None: nothing to pay, or a payment the patient may leave could not be
    /// started. When it had to be paid, the time is given back and the error says so.
    pub async fn advance(&self, t: &Tenant, db: &Db, appointment_id: &str) -> Result<Option<Request>> {
        const MINUTE: i64 = 60_000;
        let Some(a) = steps::asked(db, appointment_id).await? else { return Ok(None) };
        if let Some(r) = &a.payment_request_id {
            return po::get(db, r).await.map(Some);
        }
        let Some(bill) = a.invoice_id.clone() else { return Ok(None) };
        let now = clinicflow_store::now_ms();
        // Razorpay refuses links that end in less than 15 minutes.
        let until = a.hold_expires_at.unwrap_or(now + 24 * 60 * MINUTE).max(now + 16 * MINUTE);
        match self.request_part(t, db, &[bill], "link", None, Some(po::Part { amount: a.amount, until })).await {
            Ok(r) => {
                steps::keep_request(db, appointment_id, &r.id).await?;
                Ok(Some(r))
            }
            Err(e) => {
                tracing::warn!(tenant = %t.slug, error = %e, "advance payment not started");
                if a.status != "pending_payment" {
                    return Ok(None);
                }
                steps::release(db, appointment_id, "Online payment could not be started").await?;
                Err(StoreError::Remote("Online payment is not working right now, so the time was not booked. Please try again or call the clinic.".into()))
            }
        }
    }

    /// Give back the times whose payment did not come. The link is closed first, so nobody pays for a time that is gone.
    pub async fn release_unpaid(&self, db: &Db) -> Result<usize> {
        let mut n = 0;
        for a in steps::holds_over(db).await? {
            if let Some(r) = &a.payment_request_id {
                let r = po::get(db, r).await?;
                if let Err(e) = self.cancel(db, &r).await {
                    tracing::warn!(error = %e, "payment link not closed");
                    // The gateway cannot be reached: wait, but not for ever.
                    if a.hold_expires_at.unwrap_or(0) + 30 * 60_000 > clinicflow_store::now_ms() {
                        continue;
                    }
                }
            }
            n += usize::from(steps::release(db, &a.appointment_id, "Not paid in time").await?);
        }
        Ok(n)
    }

    async fn request_part(&self, t: &Tenant, db: &Db, bills: &[String], kind: &str, user_id: Option<&str>, part: Option<po::Part>) -> Result<Request> {
        let k = self.keys(db).await?;
        let ask = match po::begin(db, bills, kind, user_id, part).await? {
            Begun::Again(r) => return Ok(r),
            Begun::New(a) => a,
        };
        let back = self.public_url.as_ref().filter(|_| t.has_module("patient_portal")).map(|u| format!("{u}/p/{}", t.slug));
        match self.gateway.make(&k, &ask, back.as_deref()).await {
            Ok(m) => {
                po::made(db, &ask.request_id, &m.external_id, m.url.as_deref(), m.image_url.as_deref()).await?;
                po::get(db, &ask.request_id).await
            }
            Err(e) => {
                po::close(db, &ask.request_id, "failed").await?;
                Err(e)
            }
        }
    }

    /// Ask the gateway how a request stands and write down what it says.
    pub async fn check(&self, db: &Db, r: &Request) -> Result<()> {
        let Some(external) = r.external_id.as_deref().filter(|_| r.status == "created") else { return Ok(()) };
        if !po::may_check(db, &r.id).await? {
            return Ok(());
        }
        self.look(db, r, external).await
    }

    async fn look(&self, db: &Db, r: &Request, external: &str) -> Result<()> {
        let k = self.keys(db).await?;
        match self.gateway.state(&k, &r.kind, external).await? {
            State::Paid { payment_id, amount } => po::settle(db, &r.id, &payment_id, amount).await.map(drop),
            State::Closed => po::close(db, &r.id, "expired").await,
            State::Open if po::over(r) => po::close(db, &r.id, "expired").await,
            // Paid at the counter meanwhile: nobody should pay it again.
            State::Open if !po::still_due(db, r).await? => self.stop(db, &k, r, external).await,
            State::Open => Ok(()),
        }
    }

    async fn stop(&self, db: &Db, k: &Keys, r: &Request, external: &str) -> Result<()> {
        match self.gateway.cancel(k, &r.kind, external).await {
            Ok(()) => po::close(db, &r.id, "cancelled").await,
            // It may have been paid in this very moment.
            Err(e) => match self.gateway.state(k, &r.kind, external).await? {
                State::Paid { payment_id, amount } => po::settle(db, &r.id, &payment_id, amount).await.map(drop),
                State::Closed => po::close(db, &r.id, "cancelled").await,
                State::Open => Err(e),
            },
        }
    }

    pub async fn cancel(&self, db: &Db, r: &Request) -> Result<()> {
        let Some(external) = r.external_id.as_deref().filter(|_| r.status == "created") else { return Ok(()) };
        self.stop(db, &self.keys(db).await?, r, external).await
    }

    /// Practice mode only: act as if the patient paid.
    pub async fn pretend(&self, db: &Db, r: &Request) -> Result<()> {
        if !self.practice() {
            return Err(StoreError::NotFound);
        }
        po::settle(db, &r.id, &format!("practice-{}", &r.id[r.id.len().saturating_sub(8)..]), r.amount).await.map(drop)
    }

    /// Razorpay's webhook. None: the signature is not right.
    pub async fn webhook(&self, t: &Tenant, body: &[u8], signature: &str) -> Result<Option<()>> {
        let db = self.tenants.db(t).await?;
        let Some(sealed) = po::account(&db).await?.and_then(|a| a.webhook_sealed) else { return Ok(None) };
        if !signed(&self.tenants.sealer().open(&sealed)?, body, signature) {
            return Ok(None);
        }
        let v: Value = serde_json::from_slice(body).map_err(|_| StoreError::Invalid("Not JSON".into()))?;
        let at = match v["event"].as_str() {
            Some("payment_link.paid") => "payment_link",
            Some("qr_code.credited") => "qr_code",
            _ => return Ok(Some(())),
        };
        let payment = &v["payload"]["payment"]["entity"];
        let (Some(external), Some(id), Some(amount)) = (v["payload"][at]["entity"]["id"].as_str(), payment["id"].as_str(), payment["amount"].as_i64()) else {
            return Err(StoreError::Invalid("The event names no payment".into()));
        };
        // One made by another server of this company, or in Razorpay itself, is not ours to write.
        if let Some(r) = po::by_external(&db, external).await? {
            po::settle(&db, &r.id, id, amount).await?;
        }
        Ok(Some(()))
    }

    /// Can companies pay their plan bills here?
    pub fn company_ready(&self) -> bool {
        self.own.is_some()
    }

    /// The link to pay a plan bill; the one made before while it can still be paid.
    pub async fn company_link(&self, bill: &str) -> Result<String> {
        let k = self.own.as_ref().ok_or_else(|| StoreError::Invalid("Paying online is not set up. Please call us.".into()))?;
        let c = self.tenants.control();
        self.check_bill(k, &plans::bill_by_id(c, bill).await?).await?;
        let b = plans::bill_by_id(c, bill).await?;
        if b.status != "open" {
            return Err(StoreError::Conflict("This bill is already closed".into()));
        }
        let now = clinicflow_store::now_ms();
        if let (Some(url), Some(until)) = (&b.link_url, b.link_until)
            && until > now + 10 * 60_000
        {
            return Ok(url.clone());
        }
        let until = now + 24 * 3_600_000;
        let ask = Ask {
            // Razorpay takes one link for a reference: a new one each time.
            request_id: clinicflow_domain::new_id(),
            kind: "link".into(),
            amount: b.amount,
            description: format!("{}, {} plan", b.number, b.plan_name),
            clinic: b.company.clone(),
            patient: None,
            phone: None,
            expires_at: until,
        };
        let m = self.gateway.make(k, &ask, self.public_url.as_deref()).await?;
        let url = m.url.ok_or_else(|| StoreError::Remote("Razorpay sent no link".into()))?;
        plans::keep_link(c, bill, Some((&m.external_id, &url, until))).await?;
        Ok(url)
    }

    async fn check_bill(&self, k: &Keys, b: &plans::Bill) -> Result<()> {
        let Some(link) = b.link_id.as_deref().filter(|_| b.status == "open") else { return Ok(()) };
        let c = self.tenants.control();
        match self.gateway.state(k, "link", link).await? {
            State::Paid { payment_id, .. } => plans::close_bill(c, &b.id, "paid", &payment_id, None).await.map(drop),
            State::Closed => plans::keep_link(c, &b.id, None).await,
            State::Open => Ok(()),
        }
    }

    /// Before super admin closes a bill by hand: its link stops, and a payment made meanwhile is written down first.
    pub async fn drop_company_link(&self, bill: &str) -> Result<()> {
        let Some(k) = &self.own else { return Ok(()) };
        let b = plans::bill_by_id(self.tenants.control(), bill).await?;
        self.check_bill(k, &b).await?;
        let b = plans::bill_by_id(self.tenants.control(), bill).await?;
        match b.link_id.as_deref().filter(|_| b.status == "open") {
            Some(link) => self.gateway.cancel(k, "link", link).await,
            None => Ok(()),
        }
    }

    /// Ask about the plan bills with an open link: one company's when it opens Settings › Plan, or everyone's.
    pub async fn check_company_bills(&self, tenant: Option<&str>) -> Result<()> {
        let Some(k) = &self.own else { return Ok(()) };
        for b in plans::asked(self.tenants.control()).await? {
            if tenant.is_none_or(|t| t == b.tenant_id)
                && let Err(e) = self.check_bill(k, &b).await
            {
                tracing::warn!(bill = %b.number, error = %e, "plan bill not checked");
            }
        }
        Ok(())
    }

    /// Practice mode only: act as if the company paid.
    pub async fn pretend_company(&self, bill: &str) -> Result<()> {
        if !self.practice() {
            return Err(StoreError::NotFound);
        }
        plans::close_bill(self.tenants.control(), bill, "paid", "practice", None).await.map(drop)
    }

    /// Ask about every company's open requests (the server calls this every few minutes).
    pub async fn sweep(&self) -> Result<()> {
        self.check_company_bills(None).await?;
        for t in self.tenants.all_active().await? {
            if let Err(e) = self.sweep_one(&t).await {
                tracing::warn!(tenant = %t.slug, error = %e, "online payments not checked");
            }
        }
        Ok(())
    }

    async fn sweep_one(&self, t: &Tenant) -> Result<()> {
        let db = self.tenants.db(t).await?;
        self.release_unpaid(&db).await?;
        for r in po::open_requests(&db).await? {
            if let Err(e) = self.check(&db, &r).await {
                tracing::warn!(tenant = %t.slug, error = %e, "payment request not checked");
            }
        }
        Ok(())
    }
}

/// HMAC-SHA256 of the raw body in hex, compared in constant time.
fn signed(secret: &str, body: &[u8], signature: &str) -> bool {
    let s = signature.trim();
    let tag: Option<Vec<u8>> =
        (s.len() == 64 && s.is_ascii()).then(|| (0..32).map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()).collect::<Option<Vec<u8>>>()).flatten();
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret.as_bytes());
    tag.is_some_and(|t| ring::hmac::verify(&key, body, &t).is_ok())
}
