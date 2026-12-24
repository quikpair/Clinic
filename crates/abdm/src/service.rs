//! What ClinicFlow does with ABDM: connect, link a patient's ABHA, offer visits, take ABDM's calls, and send records.

use crate::crypto;
use crate::gateway::{At, CareContext, Creds, Gateway, Profile};
use clinicflow_domain::fhir::{instant, since};
use clinicflow_domain::new_id;
use clinicflow_store::repo::abdm::{self, Abha, Connection, ConnectionIn, Consent, Token, Visit};
use clinicflow_store::repo::{fhir, patient_record};
use clinicflow_store::{Db, Result, StoreError, Tenant, Tenants, day_ms, now_ms};
use md5::{Digest, Md5};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub const MODULE: &str = "abdm";
/// Look for visits to offer this often.
const EVERY_MS: i64 = 10 * 60_000;

#[derive(Clone)]
pub struct Abdm {
    pub gateway: Arc<dyn Gateway>,
    tenants: Tenants,
    swept: Arc<Mutex<HashMap<String, i64>>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Linking {
    pub linked: bool,
    pub profile: Profile,
    /// What differs from the patient's record: name | gender | year_of_birth.
    pub differs: Vec<&'static str>,
}

/// `consent/request/hip/notify`… The start of the path has changed between ABDM's versions, the end has not.
fn kind(path: &str) -> Option<&'static str> {
    let path = path.trim_matches('/').to_lowercase().replace('_', "-");
    [
        ("consent/request/hip/notify", "consent"),
        ("hip/health-information/request", "request"),
        ("link/on-carecontext", "linked"),
        ("token/on-generate-token", "token"),
    ]
    .into_iter()
    .find(|(end, _)| path.ends_with(end))
    .map(|(_, k)| k)
}

/// ABDM's times, with or without an offset (then UTC), in Unix ms.
fn time(v: &Value) -> Option<i64> {
    let s = v.as_str()?;
    since(&format!("ge{s}")).or_else(|| since(&format!("ge{s}Z"))).map(|t| t.1)
}

/// `91123456789012` or with dashes, as `91-1234-5678-9012`; or an address like `asha.nair@abdm`.
fn tidy(abha: &str) -> Result<String> {
    let a = abha.trim();
    let digits: String = a.chars().filter(|c| *c != '-' && *c != ' ').collect();
    if digits.len() == 14 && digits.chars().all(|c| c.is_ascii_digit()) {
        return Ok(format!("{}-{}-{}-{}", &digits[..2], &digits[2..6], &digits[6..10], &digits[10..]));
    }
    let good = a.split_once('@').is_some_and(|(n, at)| {
        (3..=60).contains(&n.len())
            && n.starts_with(|c: char| c.is_ascii_alphanumeric())
            && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_'))
            && (2..=20).contains(&at.len())
            && at.chars().all(|c| c.is_ascii_lowercase())
    });
    if good { Ok(a.to_lowercase()) } else { Err(StoreError::Invalid("An ABHA is 14 digits, or an address like name@abdm".into())) }
}

fn differs(p: &abdm::Person, profile: &Profile) -> Vec<&'static str> {
    let plain = |s: &str| s.chars().filter(|c| c.is_alphabetic()).flat_map(char::to_lowercase).collect::<String>();
    let mut out = vec![];
    if !profile.name.is_empty() && plain(&profile.name) != plain(p.full_name.as_deref().unwrap_or_default()) {
        out.push("name");
    }
    let first = |s: &Option<String>| s.as_deref().and_then(|s| s.chars().next()).map(|c| c.to_ascii_lowercase());
    if let (Some(a), Some(b)) = (first(&profile.gender), first(&p.gender))
        && a != b
    {
        out.push("gender");
    }
    let year = p.birth_date.as_deref().and_then(|d| d.get(..4)?.parse::<i64>().ok());
    if let (Some(a), Some(b)) = (profile.year_of_birth, year)
        && (a - b).abs() > if p.birth_date_estimated == 1 { 2 } else { 0 }
    {
        out.push("year_of_birth");
    }
    out
}

impl Abdm {
    pub fn new(gateway: Arc<dyn Gateway>, tenants: Tenants) -> Abdm {
        Abdm { gateway, tenants, swept: Arc::default() }
    }

    fn creds(&self, c: &Connection) -> Result<Creds> {
        Ok(Creds { environment: c.environment.clone(), client_id: c.client_id.clone(), secret: self.tenants.sealer().open(&c.secret_sealed)? })
    }

    async fn ready(&self, db: &Db) -> Result<(Connection, Creds)> {
        let c = abdm::connection(db).await?.filter(|c| c.status == "verified");
        let c = c.ok_or_else(|| StoreError::Conflict("ABDM is not connected yet. A company admin connects it in Settings.".into()))?;
        let creds = self.creds(&c)?;
        Ok((c, creds))
    }

    // ------------------------------------------------------------ connection

    /// Save the connection and try it. The answer is in its `status`.
    pub async fn save(&self, t: &Tenant, db: &Db, c: ConnectionIn) -> Result<()> {
        let (c, ids) = abdm::check(c)?;
        let old = abdm::connection(db).await?;
        let sealed = match (&old, c.client_secret.as_str()) {
            (Some(o), "") => o.secret_sealed.clone(),
            (None, "") => return Err(StoreError::Invalid("Enter the client secret ABDM gave you".into())),
            (_, s) => self.tenants.sealer().seal(s)?,
        };
        self.tenants.abdm_register(&t.id, &c.environment, &ids).await?;
        abdm::save_connection(db, &c, &sealed, "configured").await?;
        self.verify(db).await
    }

    pub async fn verify(&self, db: &Db) -> Result<()> {
        let c = abdm::connection(db).await?.ok_or_else(|| StoreError::Conflict("ABDM is not connected yet".into()))?;
        let r = self.gateway.sign_in(&self.creds(&c)?).await;
        abdm::log(db, "out", "sign-in", None, r.as_ref().map(|_| "").map_err(String::as_str)).await?;
        abdm::checked(db, r.err().as_deref()).await
    }

    // ------------------------------------------------------------ a patient's ABHA

    /// Look the ABHA up and put it on the record; when ABDM's details differ, only once staff `confirm`.
    pub async fn link_patient(&self, db: &Db, patient_id: &str, abha: &str, confirm: bool, user_id: &str) -> Result<Linking> {
        let abha = tidy(abha)?;
        let (_, creds) = self.ready(db).await?;
        let person = abdm::person(db, patient_id).await?;
        let found = self.gateway.find(&creds, &abha).await;
        let note = found.as_ref().map(|p| if p.is_some() { "found" } else { "not known" }).map_err(String::as_str);
        abdm::log(db, "out", "look up ABHA", None, note).await?;
        let profile =
            found.map_err(StoreError::Remote)?.ok_or_else(|| StoreError::Invalid("ABDM does not know this ABHA. Check it with the patient.".into()))?;
        let differs = differs(&person, &profile);
        if !differs.is_empty() && !confirm {
            return Ok(Linking { linked: false, profile, differs });
        }
        let mut tx = db.begin().await?;
        abdm::set_abha(&mut tx, &person.id, &Abha { number: profile.number.clone(), address: Some(profile.address.clone()) }).await?;
        tx.commit().await?;
        let how = if differs.is_empty() { String::new() } else { format!(", though {} differs", differs.join(", ").replace('_', " ")) };
        patient_record::log_access(db, &person.id, Some(user_id), "edit", Some(&format!("ABHA {} linked{how}", profile.address))).await?;
        // The visits so far; a failure is kept with each visit and tried again.
        if let Err(e) = self.offer(db, Some(&person.id), true).await {
            tracing::warn!(error = %e, "visits could not be offered");
        }
        Ok(Linking { linked: true, profile, differs })
    }

    pub async fn unlink_patient(&self, db: &Db, patient_id: &str, user_id: &str) -> Result<()> {
        let mut tx = db.begin().await?;
        abdm::remove_abha(&mut tx, patient_id).await?;
        tx.commit().await?;
        patient_record::log_access(db, patient_id, Some(user_id), "edit", Some("ABHA removed")).await
    }

    // ------------------------------------------------------------ visits

    /// Offer finished visits to their patients' ABHA. Returns how many were sent.
    pub async fn offer(&self, db: &Db, only: Option<&str>, again: bool) -> Result<usize> {
        let (c, creds) = self.ready(db).await?;
        let mut n = 0;
        for id in abdm::people(db, only).await? {
            let abha = abdm::abha(db, &id).await?;
            let Some(address) = abha.address.clone() else { continue };
            abdm::offer(db, &id, &address).await?;
            let waiting = abdm::waiting(db, &id, again).await?;
            if waiting.is_empty() {
                continue;
            }
            let p = abdm::person(db, &id).await?;
            let who = Profile {
                number: abha.number,
                address,
                name: p.full_name.clone().unwrap_or_else(|| p.mrn.clone()),
                gender: p.gender.clone(),
                year_of_birth: p.birth_date.as_deref().and_then(|d| d.get(..4)?.parse().ok()),
            };
            let mut by_facility: std::collections::BTreeMap<Option<String>, Vec<Visit>> = Default::default();
            for v in waiting {
                by_facility.entry(c.facility(&v.clinic_id)).or_default().push(v);
            }
            for (facility, visits) in by_facility {
                match facility {
                    None => abdm::tried(db, &visits, None, Err("This clinic has no health facility id. Add it in Settings.")).await?,
                    Some(f) => n += self.link(db, &c, &creds, &f, &who, &p.mrn, &visits).await?,
                }
            }
        }
        Ok(n)
    }

    #[allow(clippy::too_many_arguments)]
    async fn link(&self, db: &Db, c: &Connection, creds: &Creds, facility: &str, who: &Profile, mrn: &str, visits: &[Visit]) -> Result<usize> {
        let tenant = self.tenant_of(facility).await?;
        let token = match abdm::token(db, &who.address, facility).await? {
            Token::Ready(sealed) => self.tenants.sealer().open(&sealed)?,
            // The visits wait; they go when the token comes.
            Token::Coming => return Ok(0),
            Token::Missing => {
                let id = new_id();
                self.tenants.abdm_asked(&id, &tenant, &c.environment).await?;
                let got = self.gateway.link_token(creds, facility, &id, who).await;
                abdm::log(db, "out", "ask for link token", Some(&id), got.as_ref().map(|_| "").map_err(String::as_str)).await?;
                match got {
                    Err(e) => {
                        abdm::tried(db, visits, None, Err(&e)).await?;
                        return Ok(0);
                    }
                    Ok(None) => {
                        abdm::token_asked(db, &who.address, facility, &id, None).await?;
                        return Ok(0);
                    }
                    Ok(Some(t)) => {
                        abdm::token_asked(db, &who.address, facility, &id, Some(&self.tenants.sealer().seal(&t)?)).await?;
                        t
                    }
                }
            }
        };
        let id = new_id();
        self.tenants.abdm_asked(&id, &tenant, &c.environment).await?;
        let list: Vec<CareContext> = visits.iter().map(|v| CareContext { reference: v.reference.clone(), display: v.display.clone() }).collect();
        let r = self.gateway.link(creds, At { hip_id: facility, request_id: &id }, &token, who, mrn, &list).await;
        abdm::log(db, "out", "offer visits", Some(&id), r.as_ref().map(|_| format!("{} visit(s)", list.len())).as_deref().map_err(|e| e.as_str())).await?;
        abdm::tried(db, visits, Some(&id), r.as_ref().copied().map_err(String::as_str)).await?;
        if r.is_err() {
            // The token may be the reason: a new one next time.
            abdm::token_drop(db, &who.address).await?;
        }
        Ok(if r.is_ok() { list.len() } else { 0 })
    }

    async fn tenant_of(&self, facility: &str) -> Result<String> {
        let t = self.tenants.abdm_company(Some(facility), None).await?;
        t.map(|t| t.0).ok_or_else(|| StoreError::Conflict("Save the ABDM connection again: this health facility id is not registered".into()))
    }

    // ------------------------------------------------------------ ABDM's calls to us

    /// Take a call: check it is ABDM's own, keep it once, work on it later. `None`: not one of ours. `Some(false)`: the
    /// token is wrong, or no company here has that facility.
    pub async fn receive(&self, path: &str, facility: Option<&str>, bearer: Option<&str>, request_id: Option<&str>, body: Value) -> Result<Option<bool>> {
        let Some(kind) = kind(path) else { return Ok(None) };
        let answers = body["response"]["requestId"].as_str().or(body["resp"]["requestId"].as_str());
        let Some((tenant_id, environment)) = self.tenants.abdm_company(facility, answers).await? else { return Ok(Some(false)) };
        if !self.gateway.genuine(&environment, bearer.unwrap_or_default()).await {
            return Ok(Some(false));
        }
        let t = self.tenants.by_id(&tenant_id).await?;
        if t.status != "active" || !t.has_module(MODULE) {
            return Ok(Some(false));
        }
        let id = request_id.filter(|r| (1..=100).contains(&r.len())).map(String::from).unwrap_or_else(new_id);
        abdm::received(&self.tenants.db(&t).await?, &id, kind, &body).await?;
        Ok(Some(true))
    }

    pub async fn work(&self, t: &Tenant, db: &Db) -> Result<usize> {
        let calls = abdm::calls(db).await?;
        for call in &calls {
            let body: Value = serde_json::from_str(&call.payload).unwrap_or(Value::Null);
            let r = match call.kind.as_str() {
                "consent" => self.on_consent(db, &call.external_id, &body).await,
                "request" => self.on_request(t, db, &call.external_id, &body).await,
                "linked" => self.on_linked(db, &body).await,
                _ => self.on_token(db, &body).await,
            };
            let error = r.err().map(|e| e.to_string());
            if let Some(e) = &error {
                abdm::log(db, "in", &call.kind, Some(&call.external_id), Err(e)).await?;
            }
            abdm::handled(db, call, error.as_deref()).await?;
        }
        Ok(calls.len())
    }

    async fn on_token(&self, db: &Db, body: &Value) -> Result<()> {
        let id = body["response"]["requestId"].as_str().unwrap_or_default();
        let Some(token) = body["linkToken"].as_str() else {
            let why = body["error"]["message"].as_str().unwrap_or("ABDM gave no link token");
            return abdm::log(db, "in", "link token", Some(id), Err(why)).await;
        };
        let address = abdm::token_came(db, id, &self.tenants.sealer().seal(token)?).await?;
        abdm::log(db, "in", "link token", Some(id), Ok("")).await?;
        if let Some(patient) = match address {
            Some(a) => abdm::patient_of(db, &a).await?,
            None => None,
        } {
            self.offer(db, Some(&patient), true).await?;
        }
        Ok(())
    }

    async fn on_linked(&self, db: &Db, body: &Value) -> Result<()> {
        let id = body["response"]["requestId"].as_str().unwrap_or_default();
        let error = body["error"]["message"].as_str();
        if let Some(address) = abdm::answered(db, id, error).await?
            && error.is_some()
        {
            abdm::token_drop(db, &address).await?;
        }
        abdm::log(db, "in", "visits linked", Some(id), error.map_or(Ok(""), Err)).await
    }

    async fn on_consent(&self, db: &Db, request_id: &str, body: &Value) -> Result<()> {
        let n = &body["notification"];
        let d = &n["consentDetail"];
        let status = n["status"].as_str().unwrap_or_default().to_uppercase();
        let id = d["consentId"].as_str().or(n["consentId"].as_str()).filter(|i| (1..=100).contains(&i.len()));
        let (Some(id), true) = (id, matches!(status.as_str(), "GRANTED" | "REVOKED" | "EXPIRED" | "DENIED")) else {
            return Err(StoreError::Invalid("A consent without its id or status".into()));
        };
        let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(String::from);
        let list =
            |v: &Value, f: fn(&Value) -> &Value| json!(v.as_array().map(|a| a.iter().filter_map(|x| f(x).as_str()).collect::<Vec<_>>()).unwrap_or_default());
        let mut c = Consent { consent_id: id.into(), status: status.clone(), ..Default::default() };
        if status == "GRANTED" {
            let p = &d["permission"];
            for t in [&p["dataEraseAt"], &p["dateRange"]["from"], &p["dateRange"]["to"]] {
                if !t.is_null() && time(t).is_none() {
                    return Err(StoreError::Invalid("A consent with a date that cannot be read".into()));
                }
            }
            c.abha_address = text(&d["patient"]["id"]);
            c.patient_id = match &c.abha_address {
                Some(a) => abdm::patient_of(db, a).await?,
                None => None,
            };
            c.purpose = text(&d["purpose"]["text"]).or_else(|| text(&d["purpose"]["code"]));
            c.requester = text(&d["requester"]["name"]).or_else(|| text(&d["hiu"]["name"])).or_else(|| text(&d["hiu"]["id"]));
            c.hi_types = list(&d["hiTypes"], |x| x).to_string();
            c.care_contexts = list(&d["careContexts"], |x| &x["careContextReference"]).to_string();
            c.erase_at = time(&p["dataEraseAt"]);
            c.date_from = time(&p["dateRange"]["from"]);
            c.date_to = time(&p["dateRange"]["to"]);
        }
        abdm::keep_consent(db, &c).await?;
        abdm::log(db, "in", "consent", Some(request_id), Ok(&status.to_lowercase())).await?;
        let conn = abdm::connection(db).await?.ok_or(StoreError::NotFound)?;
        let body = json!({"acknowledgement": {"status": "ok", "consentId": id}, "response": {"requestId": request_id}});
        self.gateway.tell(&self.creds(&conn)?, "consent-on-notify", body).await.map_err(StoreError::Remote)
    }

    /// Somebody asks for records. Nothing goes without a live consent, and only the visits, dates and kind it covers.
    async fn on_request(&self, t: &Tenant, db: &Db, request_id: &str, body: &Value) -> Result<()> {
        let conn = abdm::connection(db).await?.ok_or(StoreError::NotFound)?;
        let creds = self.creds(&conn)?;
        let transaction = body["transactionId"].as_str().unwrap_or_default();
        let ask = &body["hiRequest"];
        let consent = match ask["consent"]["id"].as_str() {
            Some(id) => abdm::consent(db, id).await?,
            None => None,
        };
        let refused = match &consent {
            _ if transaction.is_empty() => Some("The request has no transaction id"),
            None => Some("There is no such consent"),
            Some(c) => c.refused(now_ms()),
        };
        let state = if refused.is_some() { "ERRORED" } else { "ACKNOWLEDGED" };
        let ack = json!({"hiRequest": {"transactionId": transaction, "sessionStatus": state}, "response": {"requestId": request_id}});
        self.gateway.tell(&creds, "hi-on-request", ack).await.map_err(StoreError::Remote)?;
        abdm::log(db, "in", "records asked for", Some(request_id), refused.map_or(Ok(""), Err)).await?;
        let (Some(consent), None) = (consent, refused) else { return Ok(()) };

        // The asked dates, never wider than the consent's.
        let range = &ask["dateRange"];
        let from = [consent.date_from, time(&range["from"])].into_iter().flatten().max();
        let to = [consent.date_to, time(&range["to"])].into_iter().flatten().min();
        let url = ask["dataPushUrl"].as_str().unwrap_or_default();
        let references = consent.covers();
        let mut ready = vec![];
        let mut report = vec![];
        let mut failed = |r: &str, why: &str| report.push(json!({"careContextReference": r, "hiStatus": "ERRORED", "description": why}));
        for r in &references {
            let visit = abdm::shareable(db, r, consent.abha_address.as_deref().unwrap_or_default()).await?;
            // A day counts when any part of it is inside.
            let inside = |v: &Visit| from.is_none_or(|f| day_ms(&v.visit_date) + 86_400_000 > f) && to.is_none_or(|t| day_ms(&v.visit_date) <= t);
            match visit.filter(inside) {
                Some(v) => ready.push(v),
                None => failed(r, "Not available for this consent"),
            }
        }
        let org = fhir::Org { slug: t.slug.clone(), name: t.name.clone() };
        let pages = ready.len();
        let mut sent = 0;
        for (page, v) in ready.iter().enumerate() {
            match self.send(db, &org, ask, url, transaction, (page, pages), v).await {
                Ok(()) => {
                    sent += 1;
                    let who = consent.requester.as_deref().unwrap_or("a health app");
                    patient_record::log_access(
                        db,
                        &v.patient_id,
                        None,
                        "abdm",
                        Some(&format!("Visit {} sent to {who} on the patient's consent (ABDM)", v.reference)),
                    )
                    .await?;
                    report.push(json!({"careContextReference": v.reference, "hiStatus": "DELIVERED", "description": "Delivered"}));
                }
                Err(e) => {
                    abdm::log(db, "out", "send record", Some(transaction), Err(&e)).await?;
                    report.push(json!({"careContextReference": v.reference, "hiStatus": "ERRORED", "description": "Could not be sent"}));
                }
            }
        }
        let summary = format!("{sent} of {} visit(s) sent", references.len());
        abdm::log(db, "out", "records sent", Some(transaction), if sent > 0 { Ok(&summary) } else { Err(&summary) }).await?;
        let hip = ready.first().and_then(|v| conn.facility(&v.clinic_id)).or(conn.hip_id.clone());
        let note = json!({"notification": {
            "consentId": consent.consent_id, "transactionId": transaction, "doneAt": instant(now_ms()), "notifier": {"type": "HIP", "id": hip},
            "statusNotification": {"sessionStatus": if sent > 0 { "TRANSFERRED" } else { "FAILED" }, "hipId": hip, "statusResponses": report},
        }});
        // Records already went out: a failed report must not send them again.
        if let Err(e) = self.gateway.tell(&creds, "hi-notify", note).await {
            abdm::log(db, "out", "report on sending", Some(transaction), Err(&e)).await?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn send(&self, db: &Db, org: &fhir::Org, ask: &Value, url: &str, transaction: &str, page: (usize, usize), v: &Visit) -> Result<(), String> {
        let document = fhir::consultation(db, org, &v.encounter_id).await.map_err(|e| e.to_string())?.to_string();
        let (content, material) = crypto::seal(&ask["keyMaterial"], document.as_bytes(), now_ms())?;
        let entry = json!({
            "content": content, "media": "application/fhir+json", "checksum": hex::encode(Md5::digest(document.as_bytes())), "careContextReference": v.reference,
        });
        let body = json!({"pageNumber": page.0, "pageCount": page.1, "transactionId": transaction, "entries": [entry], "keyMaterial": material});
        self.gateway.push(url, &body).await
    }

    // ------------------------------------------------------------ in the background

    fn due(&self, slug: &str) -> bool {
        let mut s = self.swept.lock().unwrap();
        let now = now_ms();
        let due = s.get(slug).is_none_or(|at| now - at >= EVERY_MS);
        if due {
            s.insert(slug.into(), now);
        }
        due
    }

    /// Work through ABDM's calls and offer new visits, for every company that has ABDM. Only online, not on a clinic PC.
    pub async fn tick(&self) -> Result<()> {
        for t in self.tenants.all_active().await?.into_iter().filter(|t| t.has_module(MODULE)) {
            if let Err(e) = self.company(&t).await {
                tracing::warn!(error = %e, company = %t.slug, "ABDM work failed");
            }
        }
        Ok(())
    }

    async fn company(&self, t: &Tenant) -> Result<()> {
        let db = self.tenants.db(t).await?;
        if clinicflow_store::sync::is_node(&db).await? {
            return Ok(());
        }
        self.work(t, &db).await?;
        if self.due(&t.slug) && abdm::connection(&db).await?.is_some_and(|c| c.status == "verified") {
            self.offer(&db, None, false).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_and_ids_are_read() {
        assert_eq!(kind("/api/v3/consent/request/hip/notify"), Some("consent"));
        assert_eq!(kind("api/v3/hip/health-information/request"), Some("request"));
        assert_eq!((kind("api/v3/link/on_carecontext"), kind("v3/hip/link/on-carecontext")), (Some("linked"), Some("linked")));
        assert_eq!((kind("api/v3/hip/token/on-generate-token"), kind("api/v3/other")), (Some("token"), None));
        assert_eq!(tidy(" 91123456789012 ").unwrap(), "91-1234-5678-9012");
        assert_eq!(tidy("Asha.Nair@abdm").unwrap(), "asha.nair@abdm");
        for bad in ["", "123", "a@b", "asha nair@abdm", "@abdm", "x'or@abdm", "911234567890123"] {
            assert!(tidy(bad).is_err(), "{bad}");
        }
        assert_eq!(time(&json!("2026-12-23T04:30:00.123Z")), Some(1_798_000_200_000));
        assert_eq!(time(&json!("2026-12-23T04:30:00.123")), Some(1_798_000_200_000));
        assert_eq!(time(&json!("soon")), None);
    }
}
