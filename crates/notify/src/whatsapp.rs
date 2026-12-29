//! WhatsApp services: connect (Embedded Signup, new number or coexistence), receive webhooks into each tenant's
//! inbox, process the inbox (patients, delivery status, coexistence echoes, history, contacts), staff replies,
//! and the outbox worker that talks to Meta.

use crate::config::Config;
use crate::graph::{Graph, GraphError};
use crate::push::{self, Outcome, Post};
use crate::reach::{Mail, Sms};
use crate::templates::template_name;
use clinicflow_domain::roles::Role;
use clinicflow_domain::whatsapp::{self as rules, COEXISTENCE_SYNCS, Content, Event};
use clinicflow_store::repo::notifications::{self, New, To};
use clinicflow_store::repo::patient_messages::{Choices, Timing};
use clinicflow_store::repo::whatsapp::{self as wa, ConnectRow, ConvUpdate, NewMessage, Number, NumberField};
use clinicflow_store::repo::{
    attendance, bookings, feedback, patient_messages, portal, prescription, reminders, report_email, reservations, staff_push, stock_alerts,
};
use clinicflow_store::{Db, StoreError, Tenant, Tenants, now_ms, outbox};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum WaError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Graph(#[from] GraphError),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("Your plan allows {0} WhatsApp number(s). Ask us to add more.")]
    Limit(i64),
    #[error("signature does not match")]
    BadSignature,
}

pub type Result<T, E = WaError> = std::result::Result<T, E>;

/// What the browser needs to open Meta's Embedded Signup popup.
#[derive(Debug, Clone, Serialize)]
pub struct Session {
    pub driver: crate::Driver,
    pub app_id: Option<String>,
    pub config_id: Option<String>,
    pub graph_version: String,
    pub ready: bool,
}

/// What Meta's popup gave the browser.
#[derive(Debug, Clone, Deserialize)]
pub struct Complete {
    pub code: String,
    pub waba_id: String,
    /// Not sent for a WhatsApp Business app number (`FINISH_WHATSAPP_BUSINESS_APP_ONBOARDING`).
    pub phone_number_id: Option<String>,
    pub business_id: Option<String>,
    /// Two-step verification PIN for a new number; made up when not given.
    pub pin: Option<String>,
    /// Keep using the WhatsApp Business app on the phone.
    #[serde(default)]
    pub coexistence: bool,
}

/// What someone typed or tapped in the test chat.
#[derive(Debug, Clone, Deserialize)]
pub struct Typed {
    pub number_id: String,
    /// The pretend patient's phone, digits with the country code.
    pub from: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub text: String,
    /// A tapped button or list line instead of typed words.
    #[serde(default)]
    pub reply_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    pub id: String,
    pub title: String,
}

#[derive(Clone)]
pub struct WhatsApp {
    pub cfg: Config,
    pub graph: Arc<dyn Graph>,
    pub tenants: Tenants,
    /// Numbers connected through Quikpair (port step 15).
    pub(crate) quikpair: Arc<crate::quikpair::Quikpair>,
    /// Reaches the browsers' push services (port step 9e).
    push: Arc<dyn Post>,
    /// For patients WhatsApp does not reach; None when the server has no account for it (port step 8e).
    pub(crate) sms: Option<Arc<dyn Sms>>,
    pub(crate) mail: Option<Arc<dyn Mail>>,
    /// Where patients open this server, for links in SMS and email.
    public_url: Option<String>,
    /// For money asked with a booking (port step 13).
    pub(crate) payments: Option<crate::pay::Payments>,
    /// When each clinic account's reminders and templates were last looked at (Unix ms).
    swept: Arc<Mutex<HashMap<String, i64>>>,
}

/// Look for due reminders this often.
const SWEEP_EVERY_MS: i64 = 5 * 60 * 1000;
/// Ask Meta about the templates this often.
const TEMPLATES_EVERY_MS: i64 = 6 * 3_600_000;

const GREETINGS: [&str; 8] = ["hi", "hii", "hello", "hai", "menu", "0", "start", "main menu"];
const BOOK_WORDS: [&str; 5] = ["book", "booking", "appointment", "book appointment", "book follow-up"];
const STAFF_WORDS: [&str; 5] = ["staff", "agent", "help", "human", "call me"];

impl WhatsApp {
    pub fn new(cfg: Config, graph: Arc<dyn Graph>, tenants: Tenants) -> WhatsApp {
        let quikpair = Arc::new(crate::quikpair::Quikpair::new(cfg.quikpair_url.as_deref()));
        WhatsApp {
            cfg,
            graph,
            tenants,
            quikpair,
            push: Arc::new(push::Http::default()),
            sms: None,
            mail: None,
            public_url: None,
            payments: None,
            swept: Arc::default(),
        }
    }

    pub fn with_push(self, push: Arc<dyn Post>) -> WhatsApp {
        WhatsApp { push, ..self }
    }

    pub fn with_reach(self, sms: Option<Arc<dyn Sms>>, mail: Option<Arc<dyn Mail>>, public_url: Option<String>) -> WhatsApp {
        WhatsApp { sms, mail, public_url: public_url.map(|u| u.trim_end_matches('/').to_owned()), ..self }
    }

    pub fn with_payments(self, payments: crate::pay::Payments) -> WhatsApp {
        WhatsApp { payments: Some(payments), ..self }
    }

    pub fn public_url(&self) -> Option<&str> {
        self.public_url.as_deref()
    }

    /// Can this server send by SMS, by email?
    pub fn reach(&self) -> (bool, bool) {
        (self.sms.is_some(), self.mail.is_some())
    }

    /// Can this server send a staff member a link by email?
    pub fn can_mail_links(&self) -> bool {
        self.mail.is_some() && self.public_url.is_some()
    }

    /// Email a staff member a link to this server. Never kept in the outbox: the link opens an account.
    pub async fn mail_link(&self, to: &str, subject: &str, link: impl Fn(&str) -> String, body: impl Fn(&str) -> String) {
        if let (Some(mail), Some(base)) = (&self.mail, &self.public_url)
            && let Err(e) = mail.send(to, "ClinicFlow", subject, &body(&link(base))).await
        {
            tracing::warn!(error = %e.message, "email not sent");
        }
    }

    pub fn session(&self) -> Session {
        Session {
            driver: self.cfg.driver,
            app_id: self.cfg.app_id.clone(),
            config_id: self.cfg.embedded_signup_config_id.clone(),
            graph_version: self.cfg.graph_version.clone(),
            ready: self.cfg.ready(),
        }
    }

    // ------------------------------------------------------------------ connect

    /// Finish Embedded Signup for `tenant` (doc 16 §2).
    pub async fn complete(&self, tenant: &Tenant, c: &Complete) -> Result<Number> {
        if !tenant.has_module("whatsapp") {
            return Err(WaError::Forbidden("WhatsApp is not in this clinic's plan".into()));
        }
        if c.code.trim().is_empty() || c.waba_id.trim().is_empty() {
            return Err(WaError::Invalid("Meta did not finish the signup. Please try again.".into()));
        }
        let db = self.tenants.db(tenant).await?;
        if wa::active_number_count(&db).await? >= tenant.whatsapp_numbers_limit {
            return Err(WaError::Limit(tenant.whatsapp_numbers_limit));
        }
        let token = self.graph.exchange_code(c.code.trim()).await?;
        let pn = match c.phone_number_id.as_deref().filter(|s| !s.is_empty()) {
            Some(p) => p.to_owned(),
            None => {
                let list = self.graph.phone_numbers(&token, &c.waba_id).await?;
                rules::pick_number(&list, c.coexistence)
                    .map_err(|n| WaError::Invalid(format!("Could not tell which number to connect ({n} found). Connect again and pick one number.")))?
            }
        };
        if self.tenants.wa_taken_elsewhere(&tenant.id, &pn, &c.waba_id).await? {
            return Err(WaError::Conflict("This WhatsApp number is already connected to another clinic".into()));
        }
        self.graph.subscribe_app(&token, &c.waba_id, self.cfg.webhook_override_url.as_deref(), self.cfg.verify_token.as_deref()).await?;
        if !c.coexistence {
            // A new API number is registered with a two-step PIN. A coexistence number is owned by the phone app.
            let pin = c
                .pin
                .clone()
                .filter(|p| p.len() == 6 && p.chars().all(|ch| ch.is_ascii_digit()))
                .unwrap_or_else(|| format!("{:06}", rand::random::<u32>() % 1_000_000));
            self.graph.register_number(&token, &pn, &pin).await?;
        }
        let details = self.graph.phone_number(&token, &pn).await?;
        if let Some(old) = wa::number_by_pn(&db, &pn).await? {
            self.leave_quikpair(&db, &old).await?;
        }
        let clinics: Vec<String> = sqlx_clinics(&db).await?;
        let mut tx = db.begin().await?;
        let number_id = wa::save_connection(
            &mut tx,
            &ConnectRow {
                waba_id: &c.waba_id,
                business_id: c.business_id.as_deref(),
                token_sealed: self.tenants.sealer().seal(&token)?,
                provider: "meta",
                via: "embedded",
                phone_number_id: &pn,
                display_phone_number: &details.display_phone_number,
                verified_name: details.verified_name.as_deref(),
                quality_rating: details.quality_rating.as_deref(),
                onboarding_type: if c.coexistence { "coexistence" } else { "new" },
                clinic_id: (clinics.len() == 1).then(|| clinics[0].clone()),
            },
        )
        .await?;
        if c.coexistence {
            for t in COEXISTENCE_SYNCS {
                outbox::enqueue(
                    &mut tx,
                    "whatsapp.coexistence_sync",
                    &format!("wa.coexistence_sync:{number_id}:{t}"),
                    &json!({"number_id": number_id, "sync_type": t}),
                )
                .await?;
            }
        }
        tx.commit().await?;
        self.tenants.wa_register(&tenant.id, &pn, &c.waba_id).await?;
        tracing::info!(tenant = %tenant.slug, phone_number_id = %pn, coexistence = c.coexistence, "whatsapp number connected");
        // What is approved already; asked again later when Meta does not answer now.
        if let Err(e) = self.check_templates(tenant).await {
            tracing::warn!(tenant = %tenant.slug, error = %e, "templates not checked");
        }
        Ok(wa::number_by_id(&db, &number_id).await?)
    }

    pub async fn disconnect(&self, tenant: &Tenant, number_id: &str) -> Result<()> {
        let db = self.tenants.db(tenant).await?;
        let n = wa::number_by_id(&db, number_id).await?;
        self.leave_quikpair(&db, &n).await?;
        wa::disconnect(&db, number_id).await?;
        self.tenants.wa_unregister(&n.phone_number_id).await?;
        Ok(())
    }

    // ------------------------------------------------------------------ webhooks

    /// The test chat: take a message as if this patient sent it and answer at once. Returns the conversation.
    pub async fn simulate(&self, db: &Db, t: &Typed) -> Result<String> {
        if self.cfg.driver != crate::Driver::Fake {
            return Err(WaError::Forbidden("The test chat works only on a server in test mode".into()));
        }
        let n = wa::number_by_id(db, &t.number_id).await?;
        let text = t.text.trim();
        if n.is_active == 0 || !(8..=15).contains(&t.from.len()) || !t.from.bytes().all(|b| b.is_ascii_digit()) {
            return Err(WaError::Invalid("Give the patient's phone with the country code, digits only".into()));
        }
        if text.is_empty() || text.chars().count() > 1000 {
            return Err(WaError::Invalid("Type a message".into()));
        }
        let wamid = format!("wamid.test.{}", clinicflow_domain::new_id());
        let mut raw = json!({"id": wamid, "from": t.from, "timestamp": (now_ms() / 1000).to_string()});
        match &t.reply_id {
            Some(id) => {
                raw["type"] = json!("interactive");
                raw["interactive"] = json!({"type": "button_reply", "button_reply": {"id": id, "title": text}});
            }
            None => {
                raw["type"] = json!("text");
                raw["text"] = json!({"body": text});
            }
        }
        let name = t.name.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        self.on_message(db, &n, &wamid, &t.from, name, now_ms(), &Content::of(&raw), &raw).await?;
        self.run_outbox(db).await?;
        Ok(wa::conversation(db, &n.id, &t.from, "bot").await?.id)
    }

    /// What the patient can tap in the last message of a chat.
    pub async fn choices(&self, db: &Db, conv: &str) -> Result<Vec<Choice>> {
        let Some((_, payload)) = wa::last_sent(db, conv, 1).await?.into_iter().next() else { return Ok(vec![]) };
        let v: Value = serde_json::from_str(&payload).unwrap_or_default();
        let act = &v["interactive"]["action"];
        let buttons = act["buttons"].as_array().into_iter().flatten().map(|b| &b["reply"]);
        let lines = act["sections"].as_array().into_iter().flatten().flat_map(|s| s["rows"].as_array().into_iter().flatten());
        Ok(buttons.chain(lines).filter_map(|c| Some(Choice { id: c["id"].as_str()?.into(), title: c["title"].as_str()?.into() })).collect())
    }

    /// `GET /webhooks/whatsapp`
    pub fn verify_subscription(&self, mode: Option<&str>, token: Option<&str>, challenge: Option<&str>) -> Option<String> {
        rules::verify_subscription(mode, token, challenge, self.cfg.verify_token.as_deref().unwrap_or_default())
    }

    /// `POST /webhooks/whatsapp`: check the signature, then store each item in its tenant's inbox (once).
    /// Returns how many new items were stored. Unknown numbers are ignored.
    pub async fn receive(&self, body: &[u8], signature: Option<&str>) -> Result<usize> {
        let secret = self.cfg.app_secret.as_deref().unwrap_or_default();
        if secret.is_empty() || !rules::verify_signature(secret, body, signature) {
            return Err(WaError::BadSignature);
        }
        let v: Value = serde_json::from_slice(body).map_err(|_| WaError::Invalid("not JSON".into()))?;
        let mut stored = 0;
        for ev in rules::parse_webhook(&v) {
            let Some(tenant_id) = self.tenants.wa_tenant(ev.phone_number_id()).await? else {
                tracing::debug!(pn = ev.phone_number_id(), "webhook for an unknown number");
                continue;
            };
            let tenant = self.tenants.by_id(&tenant_id).await?;
            let db = self.tenants.db(&tenant).await?;
            let payload = serde_json::to_value(&ev).unwrap_or(Value::Null);
            if wa::inbox_insert(&db, &ev.dedupe_key(), ev.kind(), &payload).await? {
                stored += 1;
            }
        }
        Ok(stored)
    }

    // ------------------------------------------------------------------ inbox

    /// Work through the tenant's webhook inbox.
    pub async fn process_inbox(&self, db: &Db) -> Result<usize> {
        let rows = wa::inbox_claim(db, 50).await?;
        let n = rows.len();
        for row in rows {
            let res = match serde_json::from_str::<Event>(&row.payload) {
                Ok(ev) => self.handle(db, ev).await,
                Err(e) => Err(WaError::Invalid(format!("bad inbox item: {e}"))),
            };
            match res {
                Ok(()) => wa::inbox_done(db, &row.id).await?,
                Err(e) => {
                    tracing::warn!(error = %e, kind = %row.kind, "inbox item failed");
                    wa::inbox_fail(db, &row, &e.to_string()).await?;
                }
            }
        }
        Ok(n)
    }

    async fn handle(&self, db: &Db, ev: Event) -> Result<()> {
        let Some(number) = wa::number_by_pn(db, ev.phone_number_id()).await? else { return Ok(()) };
        if number.is_active == 0 {
            return Ok(());
        }
        match ev {
            Event::Message { wamid, from, profile_name, ts, content, raw, .. } => {
                self.on_message(db, &number, &wamid, &from, profile_name, ts, &content, &raw).await
            }
            Event::Status { wamid, status, error, .. } => Ok(wa::set_status(db, &wamid, &status, error.as_deref()).await?),
            Event::Echo { wamid, to, ts, content, raw, .. } => self.on_echo(db, &number, &wamid, &to, ts, &content, &raw).await,
            Event::History { progress, chunk, .. } => self.on_history(db, &number, progress, &chunk).await,
            Event::Contacts { items, .. } => {
                for (phone, name) in rules::contact_names(&items) {
                    wa::fill_contact_name(db, &number.id, &phone, &name).await?;
                }
                wa::stamp_number(db, &number.id, "contacts_synced_at").await?;
                Ok(())
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn on_message(
        &self,
        db: &Db,
        number: &Number,
        wamid: &str,
        from: &str,
        profile_name: Option<String>,
        ts: i64,
        content: &Content,
        raw: &Value,
    ) -> Result<()> {
        let conv = wa::conversation(db, &number.id, from, "bot").await?;
        let at = if ts > 0 { ts } else { now_ms() };
        let mut tx = db.begin().await?;
        let stored = wa::insert_message(
            &mut tx,
            &NewMessage {
                conversation_id: &conv.id,
                direction: "in",
                source: "patient",
                wamid: Some(wamid),
                kind: &content.kind,
                body: content.text.as_deref(),
                payload: raw,
                status: "received",
                sent_by: None,
                at,
            },
        )
        .await?;
        if stored.is_none() {
            return Ok(()); // already handled
        }
        let reopened = conv.state == "closed";
        wa::update_conversation(
            &mut tx,
            &conv.id,
            &ConvUpdate {
                state: reopened.then(|| "bot".to_owned()),
                last_message_at: Some(at),
                last_inbound_at: Some(at),
                preview: content.text.clone(),
                add_unread: true,
                contact_name_if_empty: profile_name.clone(),
                ..Default::default()
            },
        )
        .await?;
        let state = if reopened { "bot".to_owned() } else { conv.state.clone() };
        if state == "human" {
            notifications::notify(
                &mut tx,
                New {
                    to: match conv.assigned_user_id.as_deref() {
                        Some(u) => To::User(u),
                        None => To::Role(Role::Receptionist),
                    },
                    clinic_id: number.clinic_id.as_deref(),
                    kind: "whatsapp.message",
                    title: format!("WhatsApp: {}", profile_name.or(conv.contact_name.clone()).unwrap_or_else(|| from.to_owned())),
                    body: content.text.clone().unwrap_or_default(),
                    action_url: Some(format!("/whatsapp/{}", conv.id)),
                    urgent: false,
                },
            )
            .await?;
        }
        tx.commit().await?;
        let reply = content.reply_id.as_deref().unwrap_or_default();
        if let Some(visit) = reply.strip_prefix("feedback:") {
            return self.ask_rating(db, number, &conv.id, from, visit).await;
        }
        if let Some((visit, stars)) = reply.strip_prefix("rate:").and_then(|r| r.split_once(':')) {
            return self.take_rating(db, number, &conv.id, from, visit, stars).await;
        }
        if raw["interactive"]["nfm_reply"].is_object() {
            return self.form_closed(db, number, &conv.id, from, raw).await;
        }
        if state == "bot" && number.bot_scope != "off" && rules::bot_may_answer(conv.bot_paused_until, now_ms()) {
            self.bot(db, number, &conv.id, from, content).await?;
        }
        Ok(())
    }

    /// "Rate my visit" was tapped: 5 to 1 stars from a list.
    async fn ask_rating(&self, db: &Db, number: &Number, conv_id: &str, to: &str, visit: &str) -> Result<()> {
        let rows: Vec<Value> = [(5, "Very good"), (4, "Good"), (3, "Okay"), (2, "Poor"), (1, "Very poor")]
            .iter()
            .map(|(n, word)| json!({"id": format!("rate:{visit}:{n}"), "title": "⭐".repeat(*n), "description": word}))
            .collect();
        let body = json!({"type": "interactive", "interactive": {
            "type": "list", "body": {"text": "How was your visit?"}, "action": {"button": "Choose stars", "sections": [{"title": "Stars", "rows": rows}]},
        }});
        self.queue(db, number, conv_id, to, "interactive", Some("How was your visit?"), &body, "bot", None).await
    }

    async fn take_rating(&self, db: &Db, number: &Number, conv_id: &str, from: &str, visit: &str, stars: &str) -> Result<()> {
        let answer = match feedback::rate(db, from, visit, stars.parse().unwrap_or(0), None, "whatsapp").await {
            Ok(()) => match feedback::review_url(db).await? {
                Some(url) => format!("Thank you for telling us. You can also review us on Google: {url}"),
                None => "Thank you for telling us.".into(),
            },
            Err(StoreError::Conflict(e)) => e,
            Err(StoreError::NotFound) => "This visit can no longer be rated.".into(),
            Err(e) => return Err(e.into()),
        };
        self.queue_text(db, number, conv_id, from, &answer, "bot", None).await
    }

    /// The bot greets, shows the menu, takes bookings through the clinic's steps (booking.rs) and hands over to staff.
    async fn bot(&self, db: &Db, number: &Number, conv_id: &str, to: &str, content: &Content) -> Result<()> {
        let text = content.text.as_deref().unwrap_or_default().trim().to_lowercase();
        let reply = content.reply_id.as_deref().unwrap_or_default();
        let wants_staff = reply == "menu:staff" || STAFF_WORDS.iter().any(|w| text == *w);
        let greeting = reply == "menu:main" || GREETINGS.contains(&text.as_str());
        let name = number.verified_name.clone().unwrap_or_else(|| "the clinic".into());
        // "0" is the menu, but also a baby's age.
        let greeting = greeting && !(text == "0" && clinicflow_store::repo::booking_steps::going_in(db, conv_id).await?.is_some());
        if wants_staff || greeting {
            clinicflow_store::repo::booking_steps::stop(db, conv_id).await?;
        } else if reply != "menu:book" && self.booking_answer(db, number, conv_id, to, content).await? {
            return Ok(());
        }
        let wants_booking = reply == "menu:book" || BOOK_WORDS.contains(&text.as_str());
        if wants_booking && self.start_booking(db, number, conv_id, to).await? {
            return Ok(());
        }
        if wants_staff || reply == "menu:book" || (number.bot_scope == "booking" && !greeting) || (!greeting && !reply.is_empty()) {
            let msg = if reply == "menu:book" {
                "Thank you. Please send the day and the doctor you would like to see; our staff will confirm your time here."
            } else {
                "Thank you. Our staff will reply here shortly."
            };
            if number.bot_scope != "booking" || wants_staff || reply == "menu:book" {
                self.queue_text(db, number, conv_id, to, msg, "bot", None).await?;
            }
            let mut tx = db.begin().await?;
            wa::update_conversation(&mut tx, conv_id, &ConvUpdate { state: Some("human".into()), ..Default::default() }).await?;
            notifications::notify(
                &mut tx,
                New {
                    to: To::Role(Role::Receptionist),
                    clinic_id: number.clinic_id.as_deref(),
                    kind: "whatsapp.handover",
                    title: "WhatsApp chat needs a reply".into(),
                    body: content.text.clone().unwrap_or_default(),
                    action_url: Some(format!("/whatsapp/{conv_id}")),
                    urgent: false,
                },
            )
            .await?;
            tx.commit().await?;
            return Ok(());
        }
        let hello = format!("Hello! Welcome to {name}. How can we help you today?");
        let body = json!({
            "type": "interactive",
            "interactive": {
                "type": "button",
                "body": {"text": hello},
                "action": {"buttons": [
                    {"type": "reply", "reply": {"id": "menu:book", "title": "Book appointment"}},
                    {"type": "reply", "reply": {"id": "menu:main", "title": "Main menu"}},
                    {"type": "reply", "reply": {"id": "menu:staff", "title": "Talk to staff"}}
                ]}
            }
        });
        self.queue(db, number, conv_id, to, "interactive", Some(&hello), &body, "bot", None).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn on_echo(&self, db: &Db, number: &Number, wamid: &str, to: &str, ts: i64, content: &Content, raw: &Value) -> Result<()> {
        let conv = wa::conversation(db, &number.id, to, "bot").await?;
        let at = if ts > 0 { ts } else { now_ms() };
        let mut tx = db.begin().await?;
        let stored = wa::insert_message(
            &mut tx,
            &NewMessage {
                conversation_id: &conv.id,
                direction: "out",
                source: "business_app",
                wamid: Some(wamid),
                kind: &content.kind,
                body: content.text.as_deref(),
                payload: raw,
                status: "sent",
                sent_by: None,
                at,
            },
        )
        .await?;
        if stored.is_none() {
            return Ok(());
        }
        // Staff answered from the phone: the bot keeps quiet in this chat for a while; "#bot" hands it back.
        let pause = rules::bot_pause_after_echo(content.text.as_deref(), now_ms(), self.cfg.coexistence_pause_hours);
        wa::update_conversation(
            &mut tx,
            &conv.id,
            &ConvUpdate { bot_paused_until: Some(pause), last_message_at: Some(at), preview: content.text.clone(), unread: Some(0), ..Default::default() },
        )
        .await?;
        tx.commit().await?;
        wa::stamp_number(db, &number.id, "last_app_echo_at").await?;
        Ok(())
    }

    async fn on_history(&self, db: &Db, number: &Number, progress: i64, chunk: &Value) -> Result<()> {
        let msgs = rules::history_messages(chunk);
        let mut by_thread: std::collections::BTreeMap<String, Vec<rules::HistoryMessage>> = Default::default();
        for m in msgs {
            by_thread.entry(m.wa_id.clone()).or_default().push(m);
        }
        for (wa_id, list) in by_thread {
            // Old chats arrive closed: no bot, no notifications.
            let conv = wa::conversation(db, &number.id, &wa_id, "closed").await?;
            let mut tx = db.begin().await?;
            let (mut latest, mut latest_in, mut preview) = (None::<i64>, None::<i64>, None::<String>);
            for m in list {
                let raw = json!({"id": m.wamid, "type": m.content.kind, "text": m.content.text});
                let stored = wa::insert_message(
                    &mut tx,
                    &NewMessage {
                        conversation_id: &conv.id,
                        direction: if m.inbound { "in" } else { "out" },
                        source: "history",
                        wamid: Some(&m.wamid),
                        kind: &m.content.kind,
                        body: m.content.text.as_deref(),
                        payload: &raw,
                        status: if m.inbound { "received" } else { "sent" },
                        sent_by: None,
                        at: m.ts,
                    },
                )
                .await?;
                if stored.is_none() {
                    continue;
                }
                if latest.is_none_or(|l| m.ts > l) {
                    latest = Some(m.ts);
                    preview = m.content.text.clone();
                }
                if m.inbound && latest_in.is_none_or(|l| m.ts > l) {
                    latest_in = Some(m.ts);
                }
            }
            if latest.is_some() {
                wa::update_conversation(&mut tx, &conv.id, &ConvUpdate { last_message_at: latest, last_inbound_at: latest_in, preview, ..Default::default() })
                    .await?;
            }
            tx.commit().await?;
        }
        if progress >= 100 {
            wa::stamp_number(db, &number.id, "history_synced_at").await?;
        }
        Ok(())
    }

    // ------------------------------------------------------------------ sending

    /// Staff reply from ClinicFlow's inbox. Free text only within 24 hours of the patient's last message.
    pub async fn reply(&self, db: &Db, conversation_id: &str, text: &str, user_id: &str) -> Result<()> {
        let text = text.trim();
        if text.is_empty() {
            return Err(WaError::Invalid("Type a message".into()));
        }
        let conv = wa::conversation_by_id(db, conversation_id).await?;
        if !rules::can_send_free_text(conv.last_inbound_at, now_ms()) {
            return Err(WaError::Conflict("More than 24 hours since the patient's last message. WhatsApp allows only an approved template now.".into()));
        }
        let number = wa::number_by_id(db, &conv.whatsapp_phone_number_id).await?;
        if number.is_active == 0 {
            return Err(WaError::Conflict("This WhatsApp number is disconnected".into()));
        }
        self.queue_text(db, &number, &conv.id, &conv.wa_id, text, "staff", Some(user_id)).await?;
        let mut tx = db.begin().await?;
        wa::update_conversation(&mut tx, &conv.id, &ConvUpdate { state: Some("human".into()), unread: Some(0), ..Default::default() }).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Take over, resolve, or give a chat back to the bot.
    pub async fn set_state(&self, db: &Db, conversation_id: &str, state: &str) -> Result<()> {
        if !["bot", "human", "closed"].contains(&state) {
            return Err(WaError::Invalid("state must be bot, human or closed".into()));
        }
        let mut tx = db.begin().await?;
        wa::update_conversation(
            &mut tx,
            conversation_id,
            &ConvUpdate { state: Some(state.into()), bot_paused_until: (state == "bot").then_some(None), ..Default::default() },
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn queue_text(&self, db: &Db, number: &Number, conv_id: &str, to: &str, text: &str, source: &str, user: Option<&str>) -> Result<()> {
        self.queue(db, number, conv_id, to, "text", Some(text), &json!({"type": "text", "text": {"body": text, "preview_url": false}}), source, user).await
    }

    /// Save an outgoing message as queued and hand it to the outbox, in one transaction.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn queue(
        &self,
        db: &Db,
        number: &Number,
        conv_id: &str,
        to: &str,
        kind: &str,
        preview: Option<&str>,
        body: &Value,
        source: &str,
        user: Option<&str>,
    ) -> Result<()> {
        let mut tx = db.begin().await?;
        let at = now_ms();
        let id = wa::insert_message(
            &mut tx,
            &NewMessage {
                conversation_id: conv_id,
                direction: "out",
                source,
                wamid: None,
                kind,
                body: preview,
                payload: body,
                status: "queued",
                sent_by: user,
                at,
            },
        )
        .await?
        .ok_or_else(|| WaError::Conflict("message already stored".into()))?;
        wa::update_conversation(&mut tx, conv_id, &ConvUpdate { last_message_at: Some(at), preview: preview.map(str::to_owned), ..Default::default() }).await?;
        outbox::enqueue(&mut tx, "whatsapp.send", &format!("wa.send:{id}"), &json!({"message_id": id, "number_id": number.id, "to": to, "body": body})).await?;
        tx.commit().await?;
        Ok(())
    }

    // ------------------------------------------------------------------ outbox worker

    /// Carry out due outbox jobs for one tenant.
    pub async fn run_outbox(&self, db: &Db) -> Result<usize> {
        outbox::recover_stuck(db, 10 * 60 * 1000).await?;
        let jobs = outbox::claim(db, 20).await?;
        let n = jobs.len();
        for job in jobs {
            let p = job.payload();
            if job.kind == "whatsapp.template"
                && let Some(at) = self.hold(db, &p).await?
            {
                outbox::later(db, &job, at).await?;
                continue;
            }
            let res = match job.kind.as_str() {
                "whatsapp.send" => self.job_send(db, &p).await,
                "whatsapp.template" => self.job_template(db, &p).await,
                "mail.report" => self.job_report(db, &p).await,
                staff_push::JOB => self.job_staff_push(db, &p).await,
                "whatsapp.booking_news" => self.job_booking_news(db, &p).await,
                "whatsapp.flow_publish" => self.job_flow_publish(db, &p).await,
                "whatsapp.coexistence_sync" => self.job_sync(db, &p).await,
                other => Err(WaError::Invalid(format!("unknown job {other}"))),
            };
            match res {
                Ok(()) => outbox::done(db, &job.id).await?,
                Err(WaError::Graph(g)) if !g.permanent => outbox::fail(db, &job, &g.message, false).await?,
                Err(e) => {
                    if job.kind == "whatsapp.send"
                        && let Some(mid) = p["message_id"].as_str()
                    {
                        wa::mark_sent(db, mid, None, "failed", Some(&e.to_string())).await?;
                    }
                    if job.kind == "whatsapp.template"
                        && let Some(mid) = p["message_id"].as_str()
                    {
                        patient_messages::mark(db, mid, "failed", Some(&e.to_string())).await?;
                    }
                    outbox::fail(db, &job, &e.to_string(), true).await?;
                }
            }
        }
        Ok(n)
    }

    pub(crate) async fn token(&self, db: &Db, number: &Number) -> Result<String> {
        Ok(self.tenants.sealer().open(&wa::sealed_token(db, &number.whatsapp_business_account_id).await?)?)
    }

    async fn job_send(&self, db: &Db, p: &Value) -> Result<()> {
        let (Some(mid), Some(nid), Some(to)) = (p["message_id"].as_str(), p["number_id"].as_str(), p["to"].as_str()) else {
            return Err(WaError::Invalid("bad send job".into()));
        };
        let number = wa::number_by_id(db, nid).await?;
        if number.is_active == 0 {
            return Err(WaError::Conflict("number disconnected".into()));
        }
        let token = self.token(db, &number).await?;
        let wamid = self.at(&token).send(&token, &number.phone_number_id, to, &p["body"]).await?;
        wa::mark_sent(db, mid, Some(&wamid), "sent", None).await?;
        Ok(())
    }

    /// Tell the patient on their own phone first, when they are signed in to the portal with notifications on. False:
    /// no phone took it, so WhatsApp is next.
    async fn job_push(&self, db: &Db, p: &Value) -> Result<bool> {
        let (Some(to), Some(event), Some(mid)) = (p["to"].as_str(), p["event"].as_str(), p["message_id"].as_str()) else { return Ok(false) };
        let phones = portal::phones_of(db, to).await?;
        if phones.is_empty() {
            return Ok(false);
        }
        let var = |i: usize| p["vars"][i].as_str().unwrap_or_default();
        let (title, body) = patient_messages::push_text(event, var(0), var(1), var(2));
        let keys = push::keys(&self.tenants).await?;
        let mut told = false;
        for phone in phones {
            match push::send(self.push.as_ref(), &keys, &phone, &title, &body).await {
                Outcome::Sent => told = true,
                Outcome::Gone => portal::push_gone(db, &phone.endpoint).await?,
                Outcome::Failed(e) => tracing::warn!(error = %e, "notification not sent"),
            }
        }
        if told {
            patient_messages::mark_by(db, mid, "push").await?;
        }
        Ok(told)
    }

    /// A notification for one of the staff, on their own devices.
    async fn job_staff_push(&self, db: &Db, p: &Value) -> Result<()> {
        let Some((title, phones)) = staff_push::message(db, p["id"].as_str().unwrap_or_default()).await? else { return Ok(()) };
        let keys = push::keys(&self.tenants).await?;
        for phone in phones {
            match push::send(self.push.as_ref(), &keys, &phone, &title, "Open ClinicFlow to see it.").await {
                Outcome::Sent => {}
                Outcome::Gone => staff_push::gone(db, &phone.endpoint).await?,
                Outcome::Failed(e) => tracing::warn!(error = %e, "staff notification not sent"),
            }
        }
        Ok(())
    }

    /// The key a browser subscribes with.
    pub async fn push_key(&self) -> Result<String> {
        Ok(push::keys(&self.tenants).await?.public)
    }

    /// The first notification, to show that it works; `what` they will get.
    pub async fn push_hello(&self, phone: &portal::Phone, what: &str) -> Result<()> {
        let keys = push::keys(&self.tenants).await?;
        match push::send(self.push.as_ref(), &keys, phone, "Notifications are on", what).await {
            Outcome::Sent => Ok(()),
            Outcome::Gone => Err(WaError::Invalid("This phone did not accept notifications. Turn them on in the browser's settings.".into())),
            Outcome::Failed(e) => {
                tracing::warn!(error = %e, "first notification not sent");
                Err(WaError::Invalid("Notifications could not be turned on. Please try again.".into()))
            }
        }
    }

    /// Business messages (receipts, reminders) as approved templates: `{to, event, vars: [name, detail, clinic]}`.
    async fn job_template(&self, db: &Db, p: &Value) -> Result<()> {
        let (Some(to), Some(event)) = (p["to"].as_str(), p["event"].as_str()) else { return Err(WaError::Invalid("bad template job".into())) };
        let mid = p["message_id"].as_str().unwrap_or_default();
        // The prescription was sent on purpose to WhatsApp, as a file.
        if event == prescription::EVENT {
            return if self.by_whatsapp(db, p, to, event).await? { Ok(()) } else { skip(db, mid, "WhatsApp is not connected").await };
        }
        let c = patient_messages::choices(db, to).await?;
        if let Timing::Not(why) = patient_messages::timing(db, event, p["key"].as_str().unwrap_or_default(), &c, now_ms()).await? {
            return skip(db, mid, why).await;
        }
        if self.job_push(db, p).await? {
            return Ok(());
        }
        let mut refused = None;
        let mut why = "The patient does not want WhatsApp messages";
        if c.allows("whatsapp") {
            match self.by_whatsapp(db, p, to, event).await {
                Ok(true) => return Ok(()),
                Ok(false) => why = "WhatsApp is not connected",
                Err(WaError::Graph(g)) if g.permanent => refused = Some(WaError::Graph(g)),
                Err(e) => return Err(e),
            }
        }
        if self.by_sms(db, p, to, event, &c).await? || self.by_email(db, p, event, &c).await? {
            return Ok(());
        }
        match refused {
            Some(e) => Err(e),
            None => skip(db, mid, why).await,
        }
    }

    /// A report to someone of the staff.
    async fn job_report(&self, db: &Db, p: &Value) -> Result<()> {
        let v = |k: &str| p[k].as_str().unwrap_or_default();
        let Some(mail) = &self.mail else { return Ok(()) };
        let Some(l) = report_email::letter(db, v("user"), v("time"), v("from"), v("to")).await? else { return Ok(()) };
        mail.send(&l.to, "ClinicFlow", &l.subject, &l.body)
            .await
            .map_err(|e| WaError::Graph(GraphError { status: 0, code: None, message: e.message, permanent: e.permanent }))
    }

    /// The patient's quiet hours: when to send instead.
    async fn hold(&self, db: &Db, p: &Value) -> Result<Option<i64>> {
        let (Some(to), Some(event)) = (p["to"].as_str(), p["event"].as_str()) else { return Ok(None) };
        if event == prescription::EVENT {
            return Ok(None);
        }
        let c = patient_messages::choices(db, to).await?;
        Ok(match patient_messages::timing(db, event, p["key"].as_str().unwrap_or_default(), &c, now_ms()).await? {
            Timing::At(at) => Some(at),
            _ => None,
        })
    }

    /// The patient portal of this clinic account, when the server knows its own address.
    async fn portal_link(&self, db: &Db) -> Result<String> {
        let Some(base) = &self.public_url else { return Ok(String::new()) };
        for t in self.tenants.all_active().await? {
            if t.has_module("patient_portal") && self.tenants.db(&t).await?.same(db) {
                return Ok(format!("{base}/p/{}", t.slug));
            }
        }
        Ok(String::new())
    }

    /// False: SMS is not for this message, this clinic or this patient, or it was refused.
    async fn by_sms(&self, db: &Db, p: &Value, to: &str, event: &str, c: &Choices) -> Result<bool> {
        let kind = patient_messages::kind_of(event);
        let Some(sms) = self.sms.as_ref().filter(|s| patient_messages::goes_by(event, "sms") && c.allows("sms") && s.ready(kind)) else { return Ok(false) };
        if !patient_messages::way_on(db, "sms").await? {
            return Ok(false);
        }
        let var = |i: usize| p["vars"][i].as_str().unwrap_or_default();
        let link = self.portal_link(db).await?;
        let sent = sms.send(to, kind, &[("name", var(0)), ("detail", var(1)), ("clinic", var(2)), ("link", &link)]).await;
        reached(db, p, "sms", sent).await
    }

    async fn by_email(&self, db: &Db, p: &Value, event: &str, c: &Choices) -> Result<bool> {
        let mid = p["message_id"].as_str().unwrap_or_default();
        let Some(mail) = self.mail.as_ref().filter(|_| patient_messages::goes_by(event, "email") && c.allows("email")) else { return Ok(false) };
        if !patient_messages::way_on(db, "email").await? {
            return Ok(false);
        }
        let Some(to) = patient_messages::email_of(db, mid).await? else { return Ok(false) };
        let var = |i: usize| p["vars"][i].as_str().unwrap_or_default();
        let (title, _) = patient_messages::push_text(event, "", "", "");
        let link = self.portal_link(db).await?;
        let open = if link.is_empty() { String::new() } else { format!("Open it here: {link}\n\n") };
        let body = format!("Hello {},\n\n{title}: {}.\n\n{open}{}\n", var(0), var(1), var(2));
        let sent = mail.send(&to, var(2), &title, &body).await;
        reached(db, p, "email", sent).await
    }

    /// Send the approved template. False: no WhatsApp number is connected.
    async fn by_whatsapp(&self, db: &Db, p: &Value, to: &str, event: &str) -> Result<bool> {
        let paper = event == prescription::EVENT;
        let Some(number) = wa::numbers(db).await?.into_iter().find(|n| n.is_active == 1) else { return Ok(false) };
        let Some(name) = template_name(event) else { return Err(WaError::Invalid(format!("no template for {event}"))) };
        let params: Vec<Value> = p["vars"].as_array().into_iter().flatten().map(|v| json!({"type": "text", "text": v.as_str().unwrap_or_default()})).collect();
        let mut components = vec![json!({"type": "body", "parameters": params})];
        let token = self.token(db, &number).await?;
        if paper {
            let visit = p["key"].as_str().unwrap_or_default().split(':').next().unwrap_or_default();
            let f = prescription::pdf(db, visit).await?;
            let media = self.at(&token).upload(&token, &number.phone_number_id, &f.name, "application/pdf", f.bytes).await?;
            let file = json!([{"type": "document", "document": {"id": media, "filename": f.name}}]);
            components.insert(0, json!({"type": "header", "parameters": file}));
        }
        if let ("visit.feedback_request", Some(visit)) = (event, p["key"].as_str()) {
            let payload = json!([{"type": "payload", "payload": format!("feedback:{visit}")}]);
            components.push(json!({"type": "button", "sub_type": "quick_reply", "index": "0", "parameters": payload}));
        }
        // Templates approved for today's app have a button to the clinic's own page.
        if let Some(link) = wa::templates(db, &number.waba_id).await?.into_iter().find(|t| t.name == name && t.language == "en").and_then(|t| t.link) {
            let text = json!([{"type": "text", "text": link}]);
            components.push(json!({"type": "button", "sub_type": "url", "index": "0", "parameters": text}));
        }
        let body = json!({"type": "template", "template": {"name": name, "language": {"code": "en"}, "components": components}});
        let conv = wa::conversation(db, &number.id, to, "closed").await?;
        let wamid = self.at(&token).send(&token, &number.phone_number_id, to, &body).await?;
        let mut tx = db.begin().await?;
        let preview = format!("Template: {name}");
        wa::insert_message(
            &mut tx,
            &NewMessage {
                conversation_id: &conv.id,
                direction: "out",
                source: "bot",
                wamid: Some(&wamid),
                kind: "template",
                body: Some(&preview),
                payload: &body,
                status: "sent",
                sent_by: None,
                at: now_ms(),
            },
        )
        .await?;
        wa::update_conversation(&mut tx, &conv.id, &ConvUpdate { last_message_at: Some(now_ms()), preview: Some(preview.clone()), ..Default::default() })
            .await?;
        tx.commit().await?;
        if let Some(mid) = p["message_id"].as_str() {
            patient_messages::mark(db, mid, "sent", None).await?;
        }
        Ok(true)
    }

    /// Is there a real WhatsApp number to send sign-in codes from?
    pub async fn can_send_codes(&self, db: &Db) -> Result<bool> {
        let sms = self.sms.as_ref().is_some_and(|s| s.ready("otp"));
        Ok(sms || (self.cfg.driver == crate::Driver::Meta && wa::active_number_count(db).await? > 0))
    }

    /// Send a sign-in code now: on WhatsApp, else by SMS. Straight away, not through the outbox, so the code is never
    /// stored.
    pub async fn send_code(&self, db: &Db, phone: &str, code: &str) -> Result<()> {
        let e = match self.code_by_whatsapp(db, phone, code).await {
            Ok(()) => return Ok(()),
            Err(e) => e,
        };
        let Some(sms) = self.sms.as_ref().filter(|s| s.ready("otp")) else { return Err(e) };
        sms.send(phone, "otp", &[("code", code)])
            .await
            .map_err(|f| WaError::Graph(GraphError { status: 0, code: None, message: f.message, permanent: f.permanent }))
    }

    /// Meta's authentication template: the code in the text and on the copy button.
    async fn code_by_whatsapp(&self, db: &Db, phone: &str, code: &str) -> Result<()> {
        let number = wa::numbers(db).await?.into_iter().find(|n| n.is_active == 1);
        let Some(number) = number.filter(|_| self.cfg.driver == crate::Driver::Meta || self.sms.is_none()) else {
            return Err(WaError::Conflict("WhatsApp is not connected".into()));
        };
        let param = json!([{"type": "text", "text": code}]);
        let body = json!({"type": "template", "template": {"name": "cf_login_code", "language": {"code": "en"}, "components": [
            {"type": "body", "parameters": param}, {"type": "button", "sub_type": "url", "index": "0", "parameters": param},
        ]}});
        let token = self.token(db, &number).await?;
        self.at(&token).send(&token, &number.phone_number_id, phone.trim_start_matches('+'), &body).await?;
        Ok(())
    }

    /// Coexistence: ask Meta once for the phone's contacts or chat history, within 24 hours of connecting.
    async fn job_sync(&self, db: &Db, p: &Value) -> Result<()> {
        let (Some(nid), Some(kind)) = (p["number_id"].as_str(), p["sync_type"].as_str()) else { return Err(WaError::Invalid("bad sync job".into())) };
        let number = wa::number_by_id(db, nid).await?;
        let column = if kind == "history" { "history_sync_requested_at" } else { "contacts_sync_requested_at" };
        let already = if kind == "history" { number.history_sync_requested_at } else { number.contacts_sync_requested_at };
        if number.is_active == 0 || !number.is_coexistence() || already.is_some() {
            return Ok(());
        }
        if !rules::sync_window_open(number.connected_at, now_ms()) {
            wa::set_text(db, &number.id, NumberField::SyncError, Some("Meta shares old chats and contacts only within 24 hours of connecting.")).await?;
            return Ok(());
        }
        let token = self.token(db, &number).await?;
        match self.at(&token).request_sync(&token, &number.phone_number_id, kind).await {
            Ok(()) => {}
            Err(e) if e.permanent => {
                wa::set_text(db, &number.id, NumberField::SyncError, Some(&e.message)).await?;
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        }
        wa::stamp_number(db, &number.id, column).await?;
        Ok(())
    }

    /// Do this at the next turn, whenever it was last done.
    pub(crate) fn look_again(&self, what: &str) {
        if let Ok(mut m) = self.swept.lock() {
            m.remove(what);
        }
    }

    fn due(&self, what: &str, every_ms: i64) -> bool {
        let now = now_ms();
        let Ok(mut m) = self.swept.lock() else { return false };
        let due = m.get(what).is_none_or(|last| now - last >= every_ms);
        if due {
            m.insert(what.to_owned(), now);
        }
        due
    }

    /// Process every tenant's inbox and outbox once (the server calls this every few seconds).
    pub async fn tick(&self) -> Result<usize> {
        let mut n = 0;
        // One company's trouble (its database is down) never stops the others.
        for t in self.tenants.all_active().await? {
            match self.tick_one(&t).await {
                Ok(done) => n += done,
                Err(e) => tracing::warn!(tenant = %t.slug, error = %e, "messages and reminders wait"),
            }
        }
        Ok(n)
    }

    async fn tick_one(&self, t: &clinicflow_store::Tenant) -> Result<usize> {
        let mut n = 0;
        {
            let db = self.tenants.db(t).await?;
            n += self.process_inbox(&db).await?;
            // Each device puts back what it kept aside itself, online or in the clinic.
            if t.has_module("pharmacy") && self.due(&format!("kept:{}", t.slug), SWEEP_EVERY_MS) {
                n += reservations::release_expired(&db, now_ms()).await?;
            }
            // A clinic PC hands its WhatsApp jobs to ClinicFlow online with each sync (doc 03 §10).
            if !clinicflow_store::sync::is_node(&db).await? {
                if self.due(&format!("templates:{}", t.slug), TEMPLATES_EVERY_MS)
                    && wa::active_number_count(&db).await? > 0
                    && let Err(e) = self.check_templates(t).await
                {
                    tracing::warn!(tenant = %t.slug, error = %e, "templates not checked");
                }
                if self.due(&t.slug, SWEEP_EVERY_MS) {
                    n += reminders::sweep(&db, now_ms()).await?;
                    n += bookings::mark_missed(&db, now_ms()).await?;
                    if self.mail.is_some() {
                        n += report_email::sweep(&db, now_ms()).await?;
                    }
                    if t.has_module("pharmacy") {
                        n += stock_alerts::morning(&db, now_ms()).await?;
                    }
                    if t.has_module("expenses") {
                        n += clinicflow_store::repo::expenses::sweep(&db, now_ms()).await?;
                    }
                    if t.has_module("hrm") {
                        n += attendance::sweep(&db, now_ms()).await?;
                        n += clinicflow_store::repo::payroll::sweep(&db, now_ms()).await?;
                    }
                    if t.has_module("patient_portal") || t.has_module("whatsapp") {
                        n += reminders::ask_feedback(&db, now_ms()).await?;
                    }
                }
                n += self.run_outbox(&db).await?;
            }
        }
        Ok(n)
    }
}

async fn skip(db: &Db, message_id: &str, why: &str) -> Result<()> {
    Ok(patient_messages::mark(db, message_id, "skipped", Some(why)).await?)
}

/// Write down how an SMS or email went. A refusal lets the next way have a try; a bad line is tried again later.
async fn reached(db: &Db, p: &Value, way: &str, sent: std::result::Result<(), crate::reach::Failed>) -> Result<bool> {
    match sent {
        Ok(()) => {
            patient_messages::mark_by(db, p["message_id"].as_str().unwrap_or_default(), way).await?;
            Ok(true)
        }
        Err(e) if e.permanent => {
            tracing::warn!(way, error = %e.message, "message refused");
            Ok(false)
        }
        Err(e) => Err(WaError::Graph(GraphError { status: 0, code: None, message: e.message, permanent: false })),
    }
}

pub(crate) async fn sqlx_clinics(db: &Db) -> Result<Vec<String>> {
    Ok(clinicflow_store::repo::encounters::clinic_ids(db).await?)
}
