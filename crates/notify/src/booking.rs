//! Booking on WhatsApp (mock-up docs/mockups/booking-steps.html, port step 13). The clinic's published steps are asked
//! in the chat with lists and buttons, or in one go in a form that opens inside WhatsApp once Meta has it. Both use the
//! rules of `repo::booking_steps`, the same as the web page.

use crate::flow_crypto as crypto;
use crate::whatsapp::{Result, WaError, WhatsApp};
use clinicflow_domain::Paise;
use clinicflow_domain::booking_steps::{self as rules, Block, Screen, clip};
use clinicflow_domain::whatsapp::{Content, verify_signature};
use clinicflow_store::repo::booking_steps::{self as steps, Done, Going, Live, Progress, View, Walk};
use clinicflow_store::repo::bookings::{self as bk, Appointment};
use clinicflow_store::repo::whatsapp::{self as wa, Number};
use clinicflow_store::{Db, StoreError, Tenant};
use serde_json::{Value, json};

/// Meta shows at most this many rows in a list, and this many buttons.
const ROWS: usize = 10;
const BUTTONS: usize = 3;

struct Chat<'a> {
    db: &'a Db,
    tenant: Tenant,
    number: &'a Number,
    conv: &'a str,
    to: &'a str,
}

impl WhatsApp {
    async fn chat<'a>(&self, db: &'a Db, number: &'a Number, conv: &'a str, to: &'a str) -> Result<Option<Chat<'a>>> {
        let Some(id) = self.tenants.wa_tenant(&number.phone_number_id).await? else { return Ok(None) };
        let tenant = self.tenants.by_id(&id).await?;
        Ok(tenant.has_module("booking").then_some(Chat { db, tenant, number, conv, to }))
    }

    async fn can_pay(&self, t: &Tenant, db: &Db) -> Result<bool> {
        Ok(match &self.payments {
            Some(p) => p.ready(t, db).await?,
            None => false,
        })
    }

    /// "Book appointment" was tapped. False: nobody can be booked online here, staff take it.
    pub(crate) async fn start_booking(&self, db: &Db, number: &Number, conv: &str, to: &str) -> Result<bool> {
        let Some(c) = self.chat(db, number, conv, to).await? else { return Ok(false) };
        let mut clinics: Vec<String> = vec![];
        for d in bk::online_doctors(db).await? {
            if number.clinic_id.as_ref().is_none_or(|n| *n == d.clinic_id) && !clinics.contains(&d.clinic_id) {
                clinics.push(d.clinic_id);
            }
        }
        if clinics.is_empty() {
            return Ok(false);
        }
        let mut versions = vec![];
        for k in &clinics {
            let v = steps::live(db, Some(k)).await?.version_id;
            if !versions.contains(&v) {
                versions.push(v);
            }
        }
        let version = if let [one] = versions.as_slice() { one.clone() } else { None };
        let p = Progress { clinic_id: (clinics.len() == 1).then(|| clinics[0].clone()), clinics, ..Default::default() };
        if let Some(v) = &version {
            match steps::flow(db, &number.id, v).await? {
                Some(f) if f.status == "published" => {
                    let g = steps::go(db, conv, "form", version.as_deref(), &p).await?;
                    self.send_form(&c, &g, f.meta_flow_id.as_deref().unwrap_or_default()).await?;
                    return Ok(true);
                }
                // The next patient gets the form.
                None if self.flow_endpoint().is_some() => steps::want_flow(db, &number.id, v, false).await?,
                _ => {}
            }
        }
        let g = steps::go(db, conv, "chat", version.as_deref(), &p).await?;
        self.ask_next(&c, &g, p, None).await?;
        Ok(true)
    }

    async fn send_form(&self, c: &Chat<'_>, g: &Going, flow_id: &str) -> Result<()> {
        let text = "Choose the doctor, day and time in one form. It takes about a minute.";
        let body = json!({"type": "interactive", "interactive": {
            "type": "flow", "body": {"text": text},
            "action": {"name": "flow", "parameters": {
                "flow_message_version": "3", "flow_token": self.flow_token(&c.tenant, &g.id), "flow_id": flow_id,
                "flow_cta": "Book a visit", "flow_action": "data_exchange",
            }},
        }});
        self.queue(c.db, c.number, c.conv, c.to, "interactive", Some(text), &body, "bot", None).await
    }

    // ------------------------------------------------------------------ in the chat

    /// A message while the steps are being asked. False: it was not an answer to them.
    pub(crate) async fn booking_answer(&self, db: &Db, number: &Number, conv: &str, to: &str, content: &Content) -> Result<bool> {
        let reply = content.reply_id.as_deref().unwrap_or_default();
        let tapped = reply.strip_prefix("bk:").map(|r| r.splitn(4, ':').collect::<Vec<_>>());
        let Some(g) = steps::going_in(db, conv).await? else {
            if tapped.is_some() {
                self.queue_text(db, number, conv, to, "This booking is finished or too old. Send “Hi” to start again.", "bot", None).await?;
                return Ok(true);
            }
            return Ok(false);
        };
        let Some(c) = self.chat(db, number, conv, to).await? else { return Ok(false) };
        let live = steps::live_or(db, g.booking_form_version_id.as_deref()).await?;
        let mut p = g.progress();
        let mut value = Value::from(content.text.clone().unwrap_or_default());
        if let Some(t) = &tapped {
            let (Some(id), Some(at), Some(v)) = (t.first(), t.get(1).and_then(|n| n.split_once('.')), t.get(2)) else { return Ok(true) };
            let (at, part) = (at.0.parse::<usize>().unwrap_or(0), at.1.parse::<usize>().unwrap_or(0));
            if *id != g.id {
                self.ask_next(&c, &g, p, Some("That list is from an earlier booking.")).await?;
                return Ok(true);
            }
            if *v == "more" {
                p.page += 1;
                self.ask_next(&c, &g, p, None).await?;
                return Ok(true);
            }
            if *v == "again" {
                self.start_booking(db, number, conv, to).await?;
                return Ok(true);
            }
            if (at, part) != (p.at, p.part) {
                // An earlier list: the patient changes their mind. Everything after it is asked again.
                if part == 0 && at < p.at {
                    (p.at, p.part, p.page) = (at, 0, 0);
                    p.form.clear();
                } else {
                    self.ask_next(&c, &g, p, None).await?;
                    return Ok(true);
                }
            }
            value = Value::from(t[2..].join(":"));
        }
        let all = rules::screens(&live.steps.blocks);
        let Some(s) = all.get(p.at) else { return Ok(false) };
        if s.kind == "review" {
            if value == "yes" || value.as_str().is_some_and(|v| matches!(v.trim().to_lowercase().as_str(), "yes" | "ok" | "confirm")) {
                self.finish_chat(&c, &g, &live, p, &all).await?;
            } else {
                self.ask_next(&c, &g, p, None).await?;
            }
            return Ok(true);
        }
        let walk = self.walk(&c, &live).await?;
        // A question or a new patient's details come one message at a time; a list is one answer.
        let field = match s.kind {
            "patient_new" => ["name", "age", "gender"][p.part.min(2)].to_owned(),
            "info" => rules::field(&s.blocks[p.part.min(s.blocks.len() - 1)].id),
            k => k.to_owned(),
        };
        if tapped.is_none() && !matches!(s.kind, "patient_new" | "info") {
            value = self.typed(&walk, &mut p, s, value.as_str().unwrap_or_default()).await?;
        }
        if let Err(e) = part_ok(s, p.part, &mut value) {
            self.ask_next(&c, &g, p, Some(&e)).await?;
            return Ok(true);
        }
        p.form.insert(field, value);
        p.page = 0;
        if p.part + 1 < parts(s) {
            p.part += 1;
        } else {
            let form = Value::Object(std::mem::take(&mut p.form));
            let was = p.clinic_id.clone();
            p.part = 0;
            match walk.store(&mut p, s, &form).await? {
                Ok(()) => p.at += 1,
                Err(e) => {
                    self.ask_next(&c, &g, p, Some(&e)).await?;
                    return Ok(true);
                }
            }
            if s.kind == "clinic" || p.clinic_id != was {
                // Each clinic may have its own steps.
                let v = steps::live(db, p.clinic_id.as_deref()).await?.version_id;
                steps::keep(db, &g.id, v.as_deref(), &p).await?;
                let g = steps::going(db, &g.id).await?.unwrap_or(g);
                self.ask_next(&c, &g, p, None).await?;
                return Ok(true);
            }
        }
        self.ask_next(&c, &g, p, None).await?;
        Ok(true)
    }

    async fn walk<'a>(&self, c: &Chat<'a>, live: &'a Live) -> Result<Walk<'a>> {
        Ok(Walk { db: c.db, phone: format!("+{}", c.to.trim_start_matches('+')), blocks: &live.steps.blocks, pay: self.can_pay(&c.tenant, c.db).await? })
    }

    /// A choice typed instead of tapped: its number in the list, or its words.
    async fn typed(&self, walk: &Walk<'_>, p: &mut Progress, s: &Screen, text: &str) -> Result<Value> {
        let rows = walk.show(p, s).await?.map(|v| v.rows).unwrap_or_default();
        let t = text.trim().to_lowercase();
        let by_words = || {
            let mut hit = rows.iter().filter(|r| t.len() >= 3 && r.title.to_lowercase().contains(&t));
            hit.next().filter(|_| hit.next().is_none())
        };
        let found = t.parse::<usize>().ok().and_then(|n| rows.get(n.wrapping_sub(1))).or_else(by_words);
        Ok(found.map_or(Value::Null, |r| Value::from(r.id.clone())))
    }

    /// Ask the next thing that has something to ask, and remember where we are.
    async fn ask_next(&self, c: &Chat<'_>, g: &Going, mut p: Progress, first: Option<&str>) -> Result<()> {
        let live = steps::live_or(c.db, g.booking_form_version_id.as_deref()).await?;
        let all = rules::screens(&live.steps.blocks);
        let walk = self.walk(c, &live).await?;
        let (s, view) = loop {
            let Some(s) = all.get(p.at) else { return Ok(()) };
            match walk.show(&mut p, s).await? {
                Some(v) => break (s, v),
                None => {
                    p.at += 1;
                    p.part = 0;
                }
            }
        };
        steps::keep(c.db, &g.id, g.booking_form_version_id.as_deref(), &p).await?;
        let here = format!("bk:{}:{}.{}", g.id, p.at, p.part);
        let body = ask_body(s, &p, &view, &here);
        let text = [first.unwrap_or_default(), body.0.as_str()].iter().filter(|t| !t.is_empty()).copied().collect::<Vec<_>>().join("\n\n");
        let msg = message(&text, &body.1, p.page, &here);
        let kind = if msg["type"] == "text" { "text" } else { "interactive" };
        self.queue(c.db, c.number, c.conv, c.to, kind, Some(&text), &msg, "bot", None).await
    }

    async fn finish_chat(&self, c: &Chat<'_>, g: &Going, live: &Live, mut p: Progress, all: &[Screen]) -> Result<()> {
        match self.finish(c, g, live, &p).await? {
            Ok(()) => {
                if steps::tell_once(c.db, &g.id).await? {
                    self.tell_done(c, g).await?;
                }
            }
            Err(e) => {
                // Most often the time went meanwhile: ask it again.
                p.at = all.iter().position(|s| s.kind == "date" || s.kind == "time").unwrap_or(0);
                (p.part, p.page, p.time) = (0, 0, None);
                self.ask_next(c, g, p, Some(&e)).await?;
            }
        }
        Ok(())
    }

    /// Book it, or send the request to staff, and start the payment. `Err`: what to tell the patient.
    async fn finish(&self, c: &Chat<'_>, g: &Going, live: &Live, p: &Progress) -> Result<std::result::Result<(), String>> {
        let said = |e: StoreError| match e {
            StoreError::Invalid(m) | StoreError::Conflict(m) | StoreError::Remote(m) => Ok(Err(m)),
            e => Err(WaError::from(e)),
        };
        let made = match self.walk(c, live).await?.finish(p, "whatsapp", Some(c.conv), &format!("wa:{}", g.id)).await {
            Ok(m) => m,
            Err(e) => return said(e),
        };
        let id = match &made {
            Done::Booked(a, q) => {
                if q.is_some()
                    && let Some(pay) = &self.payments
                    && let Err(e) = pay.advance(&c.tenant, c.db, &a.id).await
                {
                    return said(e);
                }
                Some(a.id.clone())
            }
            Done::Asked(_) => None,
        };
        steps::done(c.db, &g.id, id.as_deref()).await?;
        Ok(Ok(()))
    }

    /// How it went, in the chat: booked, to be paid first, or asked for.
    async fn tell_done(&self, c: &Chat<'_>, g: &Going) -> Result<()> {
        let g = steps::going(c.db, &g.id).await?.ok_or(StoreError::NotFound)?;
        let Some(id) = &g.appointment_id else {
            let p = g.progress();
            let day = p.date.as_deref().map(steps::day_words).unwrap_or_default();
            let text = format!("Thank you. We have your request for {day}. Our staff will send you the exact time here.");
            return self.queue_text(c.db, c.number, c.conv, c.to, &text, "bot", None).await;
        };
        let a = bk::get(c.db, id).await?;
        let asked = steps::asked(c.db, id).await?;
        let link = match asked.as_ref().and_then(|x| x.payment_request_id.clone()) {
            Some(r) => Some(clinicflow_store::repo::pay_online::get(c.db, &r).await?).filter(|r| r.status == "created"),
            None => None,
        };
        if a.status == "pending_payment" {
            let Some(r) = link else { return Ok(()) };
            let until = a.hold_expires_at.map(until_words).unwrap_or_default();
            let text = format!("We are keeping {} with {} for you until {until}. Pay {} to confirm it.", steps::when(&a), a.doctor_name, Paise(r.amount));
            return self.send_link(c, &text, &format!("Pay {}", Paise(r.amount)), r.url.as_deref().unwrap_or_default()).await;
        }
        self.tell_booked(c, &a, &steps::live_or(c.db, g.booking_form_version_id.as_deref()).await?).await?;
        if let Some(r) = link {
            let text = format!("If you like, pay {} now and skip the queue at the counter.", Paise(r.amount));
            self.send_link(c, &text, &format!("Pay {}", Paise(r.amount)), r.url.as_deref().unwrap_or_default()).await?;
        }
        Ok(())
    }

    async fn tell_booked(&self, c: &Chat<'_>, a: &Appointment, live: &Live) -> Result<()> {
        let mut lines = vec![format!("Your visit is booked. {} with {} at {}, for {}.", steps::when(a), a.doctor_name, a.clinic_name, a.patient_name)];
        lines.push(format!("Booking no. {}. Please come 10 minutes early.", a.appointment_no));
        lines.extend(steps::after(c.db, &live.steps.confirmation, &a.clinic_id).await?);
        let text = lines.join("\n");
        match self.public_url().filter(|_| live.steps.confirmation.view_booking && c.tenant.has_module("patient_portal")) {
            Some(u) => self.send_link(c, &text, "See booking", &format!("{u}/p/{}", c.tenant.slug)).await,
            None => self.queue_text(c.db, c.number, c.conv, c.to, &text, "bot", None).await,
        }
    }

    async fn send_link(&self, c: &Chat<'_>, text: &str, button: &str, url: &str) -> Result<()> {
        let body = json!({"type": "interactive", "interactive": {
            "type": "cta_url", "body": {"text": text}, "action": {"name": "cta_url", "parameters": {"display_text": clip(button, 20), "url": url}},
        }});
        self.queue(c.db, c.number, c.conv, c.to, "interactive", Some(text), &body, "bot", None).await
    }

    /// The payment of a booking made in a chat came, came too late, or never came.
    pub(crate) async fn job_booking_news(&self, db: &Db, p: &Value) -> Result<()> {
        let (Some(conv), Some(id), Some(news)) = (p["conversation_id"].as_str(), p["appointment_id"].as_str(), p["news"].as_str()) else {
            return Err(WaError::Invalid("bad booking job".into()));
        };
        let conv = wa::conversation_by_id(db, conv).await?;
        let number = wa::number_by_id(db, &conv.whatsapp_phone_number_id).await?;
        let Some(c) = self.chat(db, &number, &conv.id, &conv.wa_id).await? else { return Ok(()) };
        let a = bk::get(db, id).await?;
        let text = match news {
            "booked" => return self.tell_booked(&c, &a, &steps::live(db, Some(&a.clinic_id)).await?).await,
            "paid" => format!("Thank you, we have your payment for {}.", steps::when(&a)),
            "late" => {
                "Your payment came after the time was given back, so the visit is not booked. The clinic will give the money back or offer another time.".into()
            }
            _ => format!("Booking not confirmed: the payment for {} did not reach us in time. Send “Hi” to book again.", steps::when(&a)),
        };
        self.queue_text(db, &number, &conv.id, &conv.wa_id, &text, "bot", None).await
    }

    // ------------------------------------------------------------------ the form inside WhatsApp

    /// Where Meta sends the form's data. None: this server cannot be reached from outside.
    pub(crate) fn flow_endpoint(&self) -> Option<String> {
        let base = self.public_url().or_else(|| (self.cfg.driver == crate::Driver::Fake).then_some("https://clinic.example"))?;
        Some(format!("{base}/webhooks/whatsapp/flows"))
    }

    fn token_mac(&self, text: &str) -> String {
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, self.cfg.app_secret.as_deref().unwrap_or_default().as_bytes());
        ring::hmac::sign(&key, format!("flow:{text}").as_bytes()).as_ref()[..16].iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Says which company and which patient's steps a form belongs to, signed so it cannot be made up.
    pub fn flow_token(&self, t: &Tenant, progress_id: &str) -> String {
        let text = format!("{}.{progress_id}", t.id);
        format!("{text}.{}", self.token_mac(&text))
    }

    async fn token_owner(&self, token: &str) -> Result<Option<(Tenant, Db, Going)>> {
        let Some((text, mac)) = token.rsplit_once('.') else { return Ok(None) };
        if self.token_mac(text) != mac {
            return Ok(None);
        }
        let Some((tenant, id)) = text.split_once('.') else { return Ok(None) };
        let Ok(t) = self.tenants.by_id(tenant).await else { return Ok(None) };
        if t.status != "active" || !t.has_module("booking") {
            return Ok(None);
        }
        let db = self.tenants.db(&t).await?;
        Ok(steps::going(&db, id).await?.map(|g| (t, db, g)))
    }

    /// `POST /webhooks/whatsapp/flows`: the status and body Meta expects.
    pub async fn flow_request(&self, body: &[u8], signature: Option<&str>) -> Result<(u16, String)> {
        let secret = self.cfg.app_secret.as_deref().unwrap_or_default();
        if secret.is_empty() || !verify_signature(secret, body, signature) {
            return Ok((432, String::new()));
        }
        let key = crypto::key(&self.tenants).await?;
        let sent: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
        let Some((ask, session)) = crypto::open(&key, &sent) else { return Ok((421, String::new())) };
        let Some(answer) = self.form_answer(&ask, None).await? else { return Ok((427, String::new())) };
        session.seal(&answer).map(|s| (200, s)).ok_or_else(|| WaError::Invalid("The form's answer could not be sealed".into()))
    }

    /// What a form's question is answered with; None when the form is closed. `only`: the company it must belong to.
    pub(crate) async fn form_answer(&self, ask: &Value, only: Option<&str>) -> Result<Option<Value>> {
        if ask["action"] == "ping" {
            return Ok(Some(json!({"data": {"status": "active"}})));
        }
        if !ask["data"]["error"].is_null() {
            tracing::warn!(error = %ask["data"]["error"], "a phone could not show the booking form");
            return Ok(Some(json!({"data": {"acknowledged": true}})));
        }
        let Some((t, db, g)) = self.token_owner(ask["flow_token"].as_str().unwrap_or_default()).await? else { return Ok(None) };
        if (g.status != "done" && !g.live()) || only.is_some_and(|o| o != t.id) {
            return Ok(None);
        }
        self.form_step(&t, &db, &g, ask).await.map(Some)
    }

    async fn form_step(&self, t: &Tenant, db: &Db, g: &Going, ask: &Value) -> Result<Value> {
        let token = ask["flow_token"].clone();
        let success = |no: &str| json!({"screen": "SUCCESS", "data": {"extension_message_response": {"params": {"flow_token": token, "appointment_no": no}}}});
        if g.status == "done" {
            let no = match &g.appointment_id {
                Some(id) => bk::get(db, id).await?.appointment_no,
                None => String::new(),
            };
            return Ok(success(&no));
        }
        let conv = wa::conversation_by_id(db, &g.conversation_id).await?;
        let number = wa::number_by_id(db, &conv.whatsapp_phone_number_id).await?;
        let c = Chat { db, tenant: t.clone(), number: &number, conv: &conv.id, to: &conv.wa_id };
        let live = steps::live_or(db, g.booking_form_version_id.as_deref()).await?;
        let all = rules::screens(&live.steps.blocks);
        let walk = self.walk(&c, &live).await?;
        let mut p = g.progress();
        let here = all.iter().position(|s| ask["screen"].as_str() == Some(&s.id));
        let mut from = 0;
        let mut wrong = None;
        if let (Some(i), Some("data_exchange")) = (here, ask["action"].as_str()) {
            from = i;
            if all[i].kind == "review" {
                match self.finish(&c, g, &live, &p).await? {
                    Ok(()) => return Box::pin(self.form_step(t, db, &steps::going(db, &g.id).await?.ok_or(StoreError::NotFound)?, ask)).await,
                    Err(e) => {
                        wrong = Some(e);
                        p.time = None;
                        from = all.iter().position(|s| s.kind == "date" || s.kind == "time").unwrap_or(0);
                    }
                }
            } else {
                match walk.store(&mut p, &all[i], &ask["data"]).await? {
                    Ok(()) => from = i + 1,
                    Err(e) => wrong = Some(e),
                }
            }
        } else if let (Some(i), Some("BACK")) = (here, ask["action"].as_str()) {
            from = i;
        }
        let mut out = Value::Null;
        for s in &all[from..] {
            if let Some(v) = walk.show(&mut p, s).await? {
                out = form_screen(s, &v, wrong.as_deref());
                break;
            }
        }
        steps::keep(db, &g.id, g.booking_form_version_id.as_deref(), &p).await?;
        Ok(out)
    }

    /// The form was closed after booking: the same news as in the chat, once.
    pub(crate) async fn form_closed(&self, db: &Db, number: &Number, conv: &str, to: &str, raw: &Value) -> Result<()> {
        let said: Value = raw["interactive"]["nfm_reply"]["response_json"].as_str().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
        let Some((_, _, g)) = self.token_owner(said["flow_token"].as_str().unwrap_or_default()).await? else { return Ok(()) };
        let Some(c) = self.chat(db, number, conv, to).await? else { return Ok(()) };
        if g.conversation_id == conv && g.status == "done" && steps::tell_once(db, &g.id).await? {
            self.tell_done(&c, &g).await?;
        }
        Ok(())
    }

    /// New steps were published: make them forms on the numbers that use them. Returns how many are on their way.
    pub async fn want_forms(&self, t: &Tenant, db: &Db, version_id: &str, again: bool) -> Result<usize> {
        if !t.has_module("whatsapp") || self.flow_endpoint().is_none() {
            return Ok(0);
        }
        let used = steps::clinics_of(db, version_id).await?;
        let mut n = 0;
        for x in wa::numbers(db).await?.into_iter().filter(|x| x.is_active != 0 && x.clinic_id.as_ref().is_none_or(|c| used.contains(c))) {
            steps::want_flow(db, &x.id, version_id, again).await?;
            n += 1;
        }
        Ok(n)
    }

    pub(crate) async fn job_flow_publish(&self, db: &Db, p: &Value) -> Result<()> {
        let (Some(nid), Some(version)) = (p["number_id"].as_str(), p["version_id"].as_str()) else { return Err(WaError::Invalid("bad form job".into())) };
        let number = wa::number_by_id(db, nid).await?;
        // Newer steps were published meanwhile, or the number is gone.
        if number.is_active == 0 || steps::clinics_of(db, version).await?.is_empty() {
            return Ok(steps::set_flow(db, nid, version, "old", None, None).await?);
        }
        let token = self.token(db, &number).await?;
        let Some((endpoint, secret)) = self.form_address(&token, &number).await? else { return Ok(()) };
        let live = steps::version(db, version).await?;
        let made = async {
            self.at(&token).upload_flow_key(&token, &number.phone_number_id, &crypto::public_pem(&crypto::key(&self.tenants).await?)?).await?;
            // Meta wants every name to be new.
            let name = format!("Booking {} {}", &number.phone_number_id[number.phone_number_id.len().saturating_sub(4)..], &version[version.len() - 8..]);
            Ok::<_, WaError>(self.at(&token).create_flow(&token, &number.waba_id, &name, &rules::flow_json(&live.steps.blocks), &endpoint, &secret).await?)
        };
        match made.await {
            Ok((id, wrong)) if wrong.is_empty() && !id.is_empty() => steps::set_flow(db, nid, version, "published", Some(&id), None).await?,
            Ok((id, wrong)) => {
                let why = if wrong.is_empty() { "WhatsApp gave no form".to_owned() } else { clip(&wrong.join(". "), 500) };
                return Ok(steps::set_flow(db, nid, version, "failed", Some(&id).filter(|i| !i.is_empty()).map(|i| i.as_str()), Some(&why)).await?);
            }
            Err(WaError::Graph(g)) if !g.permanent => return Err(WaError::Graph(g)),
            Err(e) => return Ok(steps::set_flow(db, nid, version, "failed", None, Some(&clip(&e.to_string(), 500))).await?),
        }
        for old in steps::flows(db, nid).await?.into_iter().filter(|f| f.status == "published" && f.booking_form_version_id != version) {
            if !steps::clinics_of(db, &old.booking_form_version_id).await?.is_empty() {
                continue;
            }
            if let Some(id) = &old.meta_flow_id
                && let Err(e) = self.at(&token).deprecate_flow(&token, id).await
            {
                tracing::warn!(error = %e.message, "old booking form not closed");
            }
            steps::set_flow(db, nid, &old.booking_form_version_id, "old", None, None).await?;
        }
        Ok(())
    }
}

/// "10:12 am", in India.
fn until_words(ms: i64) -> String {
    let secs = (ms / 1000 + 19_800).rem_euclid(86_400);
    steps::clock(&format!("{:02}:{:02}", secs / 3600, secs % 3600 / 60))
}

/// Messages a screen takes in a chat.
fn parts(s: &Screen) -> usize {
    match s.kind {
        "patient_new" if s.blocks.first().is_some_and(|b| b.name_only) => 1,
        "patient_new" => 3,
        "info" => s.blocks.len(),
        _ => 1,
    }
}

/// Check one message's answer at once, so the patient is not told at the end.
fn part_ok(s: &Screen, part: usize, value: &mut Value) -> std::result::Result<(), String> {
    let text = value.as_str().unwrap_or_default().trim().to_owned();
    match (s.kind, part) {
        ("patient_new", 0) => rules::read_name(&text).map(drop),
        ("patient_new", 1) => rules::read_age(&text).map(drop),
        ("patient_new", _) => {
            let t = text.to_lowercase();
            let g = ["female", "male", "other"].into_iter().find(|g| *g == t).ok_or_else(|| "Please choose one".to_owned())?;
            *value = Value::from(g);
            Ok(())
        }
        ("info", i) => {
            let b = &s.blocks[i.min(s.blocks.len() - 1)];
            if !b.required && b.kind == "question" && matches!(text.to_lowercase().as_str(), "skip" | "-") {
                *value = Value::Null;
                return Ok(());
            }
            if b.kind == "consent" && text.eq_ignore_ascii_case("i agree") {
                *value = Value::Bool(true);
            }
            // "1, 3": choices by their numbers.
            if b.answer == "multi_choice" || b.answer == "single_choice" {
                let by_number: Option<Vec<Value>> = text
                    .split([',', ' '])
                    .filter(|x| !x.trim().is_empty())
                    .map(|x| x.trim().parse::<usize>().ok().filter(|n| (1..=b.options.len()).contains(n)).map(|n| Value::from(format!("o{}", n - 1))))
                    .collect();
                match by_number {
                    Some(v) if !v.is_empty() && b.answer == "multi_choice" => *value = v.into(),
                    Some(mut v) if v.len() == 1 => *value = v.remove(0),
                    _ => {}
                }
            }
            rules::read_answer(b, value).map(drop)
        }
        _ => Ok(()),
    }
}

struct Row {
    id: String,
    title: String,
    description: String,
}

fn row(id: &str, title: &str) -> Row {
    Row { id: id.into(), title: title.into(), description: String::new() }
}

/// The question and its choices. No choices: the patient types.
fn ask_body(s: &Screen, p: &Progress, v: &View, here: &str) -> (String, Vec<Row>) {
    let id = |x: &str| format!("{here}:{x}");
    let empty = |what: &str| (what.to_owned(), vec![row(&id("again"), "Choose again"), row("menu:staff", "Talk to staff")]);
    match s.kind {
        "patient_new" => match p.part {
            0 => ("What is the patient's full name?".into(), vec![]),
            1 => ("How old are they, in years?".into(), vec![]),
            _ => ("Gender?".into(), vec![row(&id("female"), "Female"), row(&id("male"), "Male"), row(&id("other"), "Other")]),
        },
        "info" => question(&s.blocks[p.part.min(s.blocks.len() - 1)], &id),
        "review" => {
            (format!("Please check:\n\n{}", v.intro), vec![row(&id("yes"), "Confirm"), row(&id("again"), "Start again"), row("menu:staff", "Talk to staff")])
        }
        _ if v.rows.is_empty() => empty(match s.kind {
            "date" | "time" => "There is no free time to book here right now.",
            _ => "No doctor can be booked online right now.",
        }),
        k => {
            let ask = match k {
                "clinic" => "Which clinic would you like to visit?",
                "specialty" => "Which speciality do you need?",
                "doctor" => "Which doctor would you like to see?",
                _ => v.intro.as_str(),
            };
            (ask.to_owned(), v.rows.iter().map(|r| Row { id: id(&r.id), title: r.title.clone(), description: r.description.clone() }).collect())
        }
    }
}

fn question(b: &Block, id: &dyn Fn(&str) -> String) -> (String, Vec<Row>) {
    if b.kind == "consent" {
        let link = if b.link.is_empty() { String::new() } else { format!("\n{}", b.link) };
        return (format!("{}{link}", b.text), vec![row(&id("yes"), "I agree"), row("menu:main", "I do not agree")]);
    }
    let mut text = b.text.trim().to_owned();
    if !b.help.trim().is_empty() {
        text = format!("{text}\n{}", b.help.trim());
    }
    let mut rows = match b.answer.as_str() {
        "yes_no" => vec![row(&id("yes"), "Yes"), row(&id("no"), "No")],
        "single_choice" => b.options.iter().enumerate().map(|(i, o)| row(&id(&format!("o{i}")), o)).collect(),
        "multi_choice" => {
            let list: Vec<String> = b.options.iter().enumerate().map(|(i, o)| format!("{}. {o}", i + 1)).collect();
            text = format!("{text}\n\n{}\n\nSend the numbers, for example 1, 3.", list.join("\n"));
            vec![]
        }
        "date" => {
            text = format!("{text}\nSend the date like 2026-12-25.");
            vec![]
        }
        _ => vec![],
    };
    if !b.required {
        rows.push(row(&id("skip"), "Skip"));
    }
    (text, rows)
}

/// Text, up to three buttons, or a list with "More" when it is long.
fn message(text: &str, rows: &[Row], page: usize, here: &str) -> Value {
    // Meta: 1024 letters in a body with buttons or a list.
    let body = json!({"text": clip(text, 1024)});
    let plain = rows.iter().all(|r| r.description.is_empty() && r.title.chars().count() <= 20);
    if rows.is_empty() {
        return json!({"type": "text", "text": {"body": text, "preview_url": false}});
    }
    if rows.len() <= BUTTONS && plain {
        let b: Vec<Value> = rows.iter().map(|r| json!({"type": "reply", "reply": {"id": r.id, "title": r.title}})).collect();
        return json!({"type": "interactive", "interactive": {"type": "button", "body": body, "action": {"buttons": b}}});
    }
    let per = if rows.len() > ROWS { ROWS - 1 } else { ROWS };
    let pages = rows.len().div_ceil(per);
    let page = page % pages;
    let mut out: Vec<Value> = rows
        .iter()
        .skip(page * per)
        .take(per)
        .map(|r| {
            let long = r.title.chars().count() > 24;
            let d = if long { [r.title.as_str(), r.description.as_str()].join(" ") } else { r.description.clone() };
            let mut v = json!({"id": r.id, "title": clip(&r.title, 24)});
            if !d.trim().is_empty() {
                v["description"] = json!(clip(d.trim(), 72));
            }
            v
        })
        .collect();
    if pages > 1 {
        out.push(json!({"id": format!("{here}:more"), "title": if page + 1 == pages { "Back to the first" } else { "More" }}));
    }
    json!({"type": "interactive", "interactive": {"type": "list", "body": body, "action": {"button": "Choose", "sections": [{"title": "Choose one", "rows": out}]}}})
}

/// A screen of the form with its live choices. Meta takes no empty lists: one row says there is nothing.
fn form_screen(s: &Screen, v: &View, wrong: Option<&str>) -> Value {
    let mut data = json!({});
    let list = match s.kind {
        "clinic" => "clinics",
        "specialty" => "specialties",
        "doctor" => "doctors",
        "date" => "dates",
        "time" => "times",
        "patient" => "patients",
        _ => "",
    };
    if !list.is_empty() {
        data[list] = if v.rows.is_empty() { json!([{"id": "none", "title": "Nothing free right now"}]) } else { json!(v.rows) };
    }
    if matches!(s.kind, "date" | "time") {
        data["intro"] = json!(if v.intro.is_empty() { "Please go back and choose a doctor" } else { v.intro.as_str() });
    }
    if s.kind == "review" {
        data["summary"] = json!(v.intro);
    }
    if let Some(w) = wrong {
        data["error_message"] = json!(clip(w, 200));
    }
    json!({"screen": s.id, "data": data})
}
