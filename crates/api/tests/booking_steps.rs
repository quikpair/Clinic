//! Port step 13: the clinic's booking steps on the web, in a WhatsApp chat and in the form inside WhatsApp, with
//! payment in advance. SQLite, or Postgres with CF_TEST_POSTGRES.

mod common;

use clinicflow_domain::whatsapp::sign;
use clinicflow_notify::flow_crypto as crypto;
use clinicflow_notify::whatsapp::Complete;
use clinicflow_store::repo::{booking_steps as steps, bookings as bk, demo};
use clinicflow_store::{now_ms, today};
use common::Web;
use serde_json::{Value, json};

const MODULES: &str = "booking,reception,billing,pharmacy,whatsapp,patient_portal";

fn block(kind: &str) -> Value {
    json!({"id": kind, "type": kind})
}

fn all(extra: &[Value]) -> Value {
    let mut b = vec![block("doctor"), json!({"id": "date", "type": "date", "days_ahead": 14}), json!({"id": "time", "type": "time", "mode": "choose"})];
    b.push(json!({"id": "first", "type": "question", "text": "Is this your first visit?", "answer": "yes_no", "required": true}));
    b.push(block("patient"));
    b.extend_from_slice(extra);
    json!({"blocks": b, "confirmation": {"view_booking": false, "clinic_details": true, "note": "Bring old reports."}})
}

fn pay() -> Value {
    json!({"id": "payment", "type": "payment", "amount": "fixed", "value": 10000, "required": true, "hold_minutes": 15})
}

/// A phone that passed its code.
async fn ticket(w: &Web, phone: &str) -> Value {
    let v = w.call("", "/public/demo/otp", Some(json!({"phone": phone}))).await.1;
    let code = v["test_code"].as_str().unwrap_or_else(|| panic!("{v}")).to_owned();
    w.call("", "/public/demo/verify", Some(json!({"phone": phone, "code": code}))).await.1
}

/// The first free time of a doctor in the next days: (doctor, date, time).
async fn a_time(w: &Web, skip: usize) -> (Value, String, String) {
    let info = w.call("", "/public/demo", None).await.1;
    for d in info["doctors"].as_array().unwrap() {
        for n in 1..14 {
            let date = clinicflow_domain::booking::add_days(&today(), n).unwrap();
            let path = format!("/public/demo/availability?doctor={}&clinic={}&date={date}", d["id"].as_str().unwrap(), d["clinic_id"].as_str().unwrap());
            let day = w.data("", &path, None).await;
            if let Some(t) = day["slots"].as_array().unwrap().iter().filter(|s| s["free"] == true).nth(skip) {
                return (d.clone(), date, t["time"].as_str().unwrap().to_owned());
            }
        }
    }
    panic!("no free time: {info}");
}

#[tokio::test]
async fn steps_and_payment_on_the_web() {
    let w = Web::start("steps", MODULES).await;
    let owner = w.sign_in("owner@demo", demo::PASSWORD).await;
    let desk = w.sign_in("reception@demo", demo::PASSWORD).await;
    let admin = w.sign_in("admin@demo", demo::PASSWORD).await;

    // Settings: built-in steps first; a clinic administrator only for their clinics; bad steps and payment without keys refused.
    let s = w.data(&owner, "/admin/booking-steps", None).await;
    assert_eq!((s["form"]["own"].as_bool(), s["form"]["draft"]["blocks"].as_array().unwrap().len()), (Some(false), 4), "{s}");
    assert_eq!(w.call(&desk, "/admin/booking-steps", None).await.0, 403);
    assert_eq!(w.call(&admin, "/admin/booking-steps", Some(json!({"steps": all(&[])}))).await.0, 403, "the company's steps");
    let bad = json!({"steps": {"blocks": [block("doctor")]}, "publish": true});
    assert_ne!(w.call(&owner, "/admin/booking-steps", Some(bad)).await.0, 200);
    let paid = json!({"steps": all(&[pay()]), "publish": true});
    let (code, v) = w.call(&owner, "/admin/booking-steps", Some(paid.clone())).await;
    assert!(code != 200 && v.to_string().contains("Online payment"), "{v}");

    // A draft changes nothing for patients.
    let s = w.data(&owner, "/admin/booking-steps", Some(json!({"steps": all(&[])}))).await;
    assert_eq!((s["form"]["changed"].as_bool(), s["form"]["live"]["version_id"].is_null()), (Some(true), true), "{s}");
    let i = w.call("", "/public/demo", None).await.1;
    assert!(!i["clinics"][0]["steps"].to_string().contains("first visit"), "{i}");

    let (code, v) = w.call(&owner, "/online-payment", Some(json!({"key_id": "rzp_test_abc", "key_secret": "s3cret"}))).await;
    assert_eq!(code, 200, "{v}");
    w.data(&owner, "/admin/booking-steps", Some(paid)).await;

    // The page: an answer left out is refused; then the time is kept until the money comes.
    let v = ticket(&w, "9895012345").await;
    let (d, date, time) = a_time(&w, 0).await;
    assert_eq!((d["pay"]["amount"].as_i64(), d["pay"]["required"].as_bool()), (Some(10000), Some(true)), "{d}");
    let ask = |date: &str, time: &str, key: &str, answers: Value| json!({"ticket": v["ticket"], "practitioner_id": d["id"], "clinic_id": d["clinic_id"], "date": date, "time": time, "name": "Test Meera", "age": 31, "gender": "female", "idempotency_key": key, "answers": answers});
    let (code, no) = w.call("", "/public/demo/book", Some(ask(&date, &time, "key-aaaa-1", json!({})))).await;
    assert!(code != 200 && no.to_string().contains("first visit"), "{no}");
    let b = w.data("", "/public/demo/book", Some(ask(&date, &time, "key-aaaa-1", json!({"first": "Yes"})))).await;
    assert_eq!((b["status"].as_str(), b["pay"]["amount"].as_i64()), (Some("pending_payment"), Some(10000)), "{b}");
    let b2 = w.data("", "/public/demo/book", Some(ask(&date, &time, "key-aaaa-1", json!({"first": "Yes"})))).await;
    assert_eq!(b["id"], b2["id"], "a second tap");
    let other = ticket(&w, "9895099999").await;
    let mut taken = ask(&date, &time, "key-bbbb-1", json!({"first": "No"}));
    taken["ticket"] = other["ticket"].clone();
    assert_ne!(w.call("", "/public/demo/book", Some(taken)).await.0, 200, "the time is kept");
    let me = json!({"ticket": v["ticket"], "id": b["id"]});
    assert_eq!(w.call("", "/public/demo/booking", Some(json!({"ticket": other["ticket"], "id": b["id"]}))).await.0, 404, "someone else's");

    // Paid: booked, with the money on its bill; the desk sees the answer and the money.
    let after = w.data("", "/public/demo/practice-pay", Some(me)).await;
    assert_eq!((after["status"].as_str(), after["paid"].as_i64()), (Some("booked"), Some(10000)), "{after}");
    assert!(after["after"].to_string().contains("Bring old reports"), "{after}");
    let seen = w.data(&desk, &format!("/bookings/{}", b["id"].as_str().unwrap()), None).await;
    assert_eq!((seen["paid_in_advance"].as_i64(), seen["answers"][0]["answer"].as_str()), (Some(10000), Some("Yes")), "{seen}");

    // Not paid in time: the time is free again, and money that comes later books nothing.
    let (_, date, time) = a_time(&w, 1).await;
    let c = w.data("", "/public/demo/book", Some(ask(&date, &time, "key-cccc-1", json!({"first": "No"})))).await;
    let id = c["id"].as_str().unwrap().to_owned();
    let q = w.db.sql("UPDATE appointments SET hold_expires_at = ? WHERE id = ?");
    sqlx::query(&q).bind(now_ms() - 40 * 60_000).bind(&id).execute(w.db.pool()).await.unwrap();
    w.payments.sweep().await.unwrap();
    assert_eq!(bk::get(&w.db, &id).await.unwrap().status, "cancelled");
    let bill: String = sqlx::query_scalar(&w.db.sql("SELECT i.status FROM invoices i JOIN appointments a ON a.invoice_id = i.id WHERE a.id = ?"))
        .bind(&id)
        .fetch_one(w.db.pool())
        .await
        .unwrap_or_else(|_| "none".into());
    assert!(matches!(bill.as_str(), "cancelled" | "void" | "voided" | "none"), "{bill}");
    let c = w.data("", "/public/demo/book", Some(ask(&date, &time, "key-dddd-1", json!({"first": "No"})))).await;
    // Staff may confirm without the money.
    let path = format!("/bookings/{}/confirm", c["id"].as_str().unwrap());
    assert_eq!(w.call(&desk, &path, Some(json!({}))).await.0, 200);
    assert_eq!(bk::get(&w.db, c["id"].as_str().unwrap()).await.unwrap().status, "confirmed");

    // First free times, and a request instead of a time.
    let quick = json!({"blocks": [block("doctor"), {"id": "time", "type": "time", "mode": "next_available"}, block("patient")]});
    w.data(&owner, "/admin/booking-steps", Some(json!({"steps": quick, "publish": true}))).await;
    let near = format!("/public/demo/earliest?doctor={}&clinic={}", d["id"].as_str().unwrap(), d["clinic_id"].as_str().unwrap());
    assert!(!w.data("", &near, None).await.as_array().unwrap().is_empty());
    let request = json!({"blocks": [block("doctor"), {"id": "date", "type": "date", "days_ahead": 14}, {"id": "time", "type": "time", "mode": "request"}, block("patient")]});
    w.data(&owner, "/admin/booking-steps", Some(json!({"steps": request, "publish": true}))).await;
    let mut r = ask(&date, "", "key-eeee-1", json!({}));
    r["time"] = Value::Null;
    r["period"] = json!("morning");
    let r = w.data("", "/public/demo/book", Some(r)).await;
    assert!(r["asked"].is_string(), "{r}");
    assert!(w.data(&desk, "/booking-requests", None).await.to_string().contains("Test Meera"));
}

struct Phone<'a> {
    w: &'a Web,
    pn: String,
    n: std::cell::Cell<u32>,
}

const PATIENT: &str = "919847011223";

impl Phone<'_> {
    async fn message(&self, mut m: Value) -> Vec<Value> {
        self.n.set(self.n.get() + 1);
        m["id"] = json!(format!("wamid.in.{}", self.n.get()));
        m["from"] = json!(PATIENT);
        m["timestamp"] = json!((now_ms() / 1000).to_string());
        let v = json!({"metadata": {"phone_number_id": self.pn}, "contacts": [{"wa_id": PATIENT, "profile": {"name": "Meera"}}], "messages": [m]});
        let b = serde_json::to_vec(&json!({"object": "whatsapp_business_account", "entry": [{"id": "waba1", "changes": [{"field": "messages", "value": v}]}]}))
            .unwrap();
        self.w.graph.sent.lock().unwrap().clear();
        self.w.whatsapp.receive(&b, Some(&sign("fake-secret", &b))).await.unwrap();
        self.answers().await
    }

    /// What the clinic sent since the last message.
    async fn answers(&self) -> Vec<Value> {
        self.w.whatsapp.process_inbox(&self.w.db).await.unwrap();
        // Twice, like the worker's rounds: a job may send a message.
        self.w.whatsapp.run_outbox(&self.w.db).await.unwrap();
        self.w.whatsapp.run_outbox(&self.w.db).await.unwrap();
        self.w.graph.sent.lock().unwrap().iter().map(|m| m.1.clone()).collect()
    }

    async fn say(&self, text: &str) -> Vec<Value> {
        self.message(json!({"type": "text", "text": {"body": text}})).await
    }

    /// Tap the choice with these words, or the first one.
    async fn tap(&self, last: &[Value], words: &str) -> Vec<Value> {
        let (id, title) = rows(last).into_iter().find(|r| r.1.contains(words)).unwrap_or_else(|| panic!("no “{words}” in {last:?}"));
        self.message(json!({"type": "interactive", "interactive": {"type": "list_reply", "list_reply": {"id": id, "title": title}}})).await
    }
}

fn rows(sent: &[Value]) -> Vec<(String, String)> {
    let a = &sent.last().unwrap_or_else(|| panic!("nothing sent"))["interactive"]["action"];
    let one = |v: &Value| (v["id"].as_str().unwrap().to_owned(), v["title"].as_str().unwrap().to_owned());
    let mut out: Vec<_> = a["sections"][0]["rows"].as_array().into_iter().flatten().map(one).collect();
    out.extend(a["buttons"].as_array().into_iter().flatten().map(|b| one(&b["reply"])));
    out
}

fn words(sent: &[Value]) -> String {
    serde_json::to_string(sent).unwrap()
}

#[tokio::test]
async fn steps_on_whatsapp() {
    let w = Web::start("steps-wa", MODULES).await;
    let owner = w.sign_in("owner@demo", demo::PASSWORD).await;
    let t = w.tenants.by_slug("demo").await.unwrap();
    let c = Complete { code: "abc".into(), waba_id: "waba1".into(), phone_number_id: Some("pn1".into()), business_id: None, pin: None, coexistence: false };
    let n = w.whatsapp.complete(&t, &c).await.unwrap();
    let phone = Phone { w: &w, pn: n.phone_number_id.clone(), n: Default::default() };
    phone.answers().await;
    w.call(&owner, "/online-payment", Some(json!({"key_id": "rzp_test_abc", "key_secret": "s3cret"}))).await;

    // In the chat, with the built-in steps: patient, doctor, day, time.
    let hi = phone.say("Hi").await;
    let mut m = phone.tap(&hi, "Book").await;
    let mut asked = String::new();
    let mut done = false;
    for _ in 0..14 {
        asked += &words(&m);
        if words(&m).contains("Your visit is booked") {
            done = true;
            break;
        }
        let text = words(&m);
        m = if text.contains("full name") {
            if text.contains("without numbers") { phone.say("Meera Nair").await } else { phone.say("M33ra").await }
        } else if text.contains("How old") {
            phone.say("0").await
        } else if text.contains("Gender") {
            phone.say("female").await
        } else if text.contains("Please check") {
            phone.tap(&m, "Confirm").await
        } else {
            // A list: the first choice by its number.
            assert!(rows(&m).len() <= 10, "Meta takes ten rows");
            phone.say("1").await
        };
    }
    assert!(done, "{asked}");
    assert!(asked.contains("without numbers"), "a wrong name is asked again");
    let made: (String, String) = sqlx::query_as("SELECT status, source FROM appointments WHERE source = 'whatsapp'").fetch_one(w.db.pool()).await.unwrap();
    assert_eq!(made, ("booked".into(), "whatsapp".into()));
    let old = phone.tap(&hi, "Book").await;
    phone.say("agent").await;
    assert!(steps::going_in(&w.db, &conv(&w).await).await.unwrap().is_none(), "staff took over: {old:?}");
    sqlx::query("UPDATE whatsapp_conversations SET state = 'bot'").execute(w.db.pool()).await.unwrap();

    // Published steps become a form at Meta; the button opens it.
    w.data(&owner, "/admin/booking-steps", Some(json!({"steps": all(&[pay()]), "publish": true}))).await;
    phone.answers().await;
    let calls = w.graph.calls();
    assert!(calls.iter().any(|c| c == "upload_flow_key pn1 true") && calls.iter().any(|c| c.starts_with("create_flow waba1")), "{calls:?}");
    let s = w.data(&owner, "/admin/booking-steps", None).await;
    assert_eq!(s["numbers"][0]["status"], "published", "{s}");
    let m = phone.say("book").await;
    let p = m.last().unwrap()["interactive"]["action"]["parameters"].clone();
    assert!(p["flow_id"].as_str().is_some_and(|i| i.starts_with("flow-")), "{m:?}");
    let token = p["flow_token"].as_str().unwrap().to_owned();

    // The endpoint, as the phone talks to it.
    let key = rsa::RsaPublicKey::from(&crypto::key(&w.tenants).await.unwrap());
    let ask = async |payload: Value| -> (u16, Value) {
        let (body, s) = crypto::ask(&key, &payload).unwrap();
        let b = serde_json::to_vec(&body).unwrap();
        let r = w.http.post(format!("{}/webhooks/whatsapp/flows", w.at)).header("x-hub-signature-256", sign("fake-secret", &b)).body(b).send().await.unwrap();
        let code = r.status().as_u16();
        (code, s.read(&r.text().await.unwrap()).unwrap_or(Value::Null))
    };
    assert_eq!(ask(json!({"action": "ping"})).await, (200, json!({"data": {"status": "active"}})));
    let unsigned = w.http.post(format!("{}/webhooks/whatsapp/flows", w.at)).body("{}").send().await.unwrap();
    assert_eq!(unsigned.status().as_u16(), 432);
    let junk =
        w.http.post(format!("{}/webhooks/whatsapp/flows", w.at)).header("x-hub-signature-256", sign("fake-secret", b"{}")).body("{}").send().await.unwrap();
    assert_eq!(junk.status().as_u16(), 421);
    assert_eq!(ask(json!({"action": "INIT", "flow_token": format!("{token}0")})).await.0, 427, "a made-up token");

    let mut v = ask(json!({"action": "INIT", "flow_token": token})).await.1;
    let mut seen = vec![];
    for _ in 0..12 {
        let screen = v["screen"].as_str().unwrap_or_else(|| panic!("{v}")).to_owned();
        seen.push(screen.clone());
        if screen == "SUCCESS" {
            break;
        }
        let first = |l: &str| v["data"][l][0]["id"].clone();
        let data = match screen.as_str() {
            "CLINIC" => json!({"clinic": first("clinics")}),
            "SPECIALTY" => json!({"specialty": first("specialties")}),
            "DOCTOR" => json!({"doctor": first("doctors")}),
            "DATE" => json!({"date": first("dates")}),
            "TIME" => json!({"time": first("times")}),
            "PATIENT" => json!({"patient": first("patients")}),
            "PATIENT_NEW" => json!({"name": "Meera Nair", "age": "30", "gender": "female"}),
            s if s.starts_with("INFO") => json!({"q_first": if seen.iter().filter(|x| *x == s).count() == 1 { "" } else { "yes" }}),
            _ => json!({}),
        };
        v = ask(json!({"action": "data_exchange", "flow_token": token, "screen": screen, "data": data})).await.1;
        if screen.starts_with("INFO") && data["q_first"] == "" {
            assert!(v["data"]["error_message"].as_str().is_some_and(|e| e.contains("first visit")), "{v}");
        }
    }
    assert_eq!(seen.last().unwrap(), "SUCCESS", "{seen:?}");
    let again = ask(json!({"action": "data_exchange", "flow_token": token, "screen": "REVIEW", "data": {}})).await.1;
    assert_eq!(again["screen"], "SUCCESS", "sent twice, booked once");

    // The form closes: the patient is asked to pay, once; paying confirms in the chat.
    let closed = json!({"type": "interactive", "interactive": {"type": "nfm_reply", "nfm_reply": {"name": "flow", "body": "Sent", "response_json": json!({"flow_token": token}).to_string()}}});
    let m = phone.message(closed.clone()).await;
    assert!(words(&m).contains("Pay ₹100") && words(&m).contains("cta_url"), "{m:?}");
    assert!(!words(&phone.message(closed).await).contains("Pay ₹100"), "told once");
    let (id, request): (String, String) =
        sqlx::query_as("SELECT appointment_id, payment_request_id FROM appointment_payments WHERE status = 'waiting'").fetch_one(w.db.pool()).await.unwrap();
    assert_eq!(bk::get(&w.db, &id).await.unwrap().status, "pending_payment");
    w.graph.sent.lock().unwrap().clear();
    let r = clinicflow_store::repo::pay_online::get(&w.db, &request).await.unwrap();
    w.payments.pretend(&w.db, &r).await.unwrap();
    let news = words(&phone.answers().await);
    assert!(news.contains("Your visit is booked") && news.contains("Bring old reports"), "{news}");
    assert_eq!(bk::get(&w.db, &id).await.unwrap().status, "booked");

    // Newer steps: a new form, and the old one is closed at Meta.
    w.data(&owner, "/admin/booking-steps", Some(json!({"steps": all(&[]), "publish": true}))).await;
    phone.answers().await;
    assert!(w.graph.calls().iter().any(|c| c.starts_with("deprecate_flow ")), "{:?}", w.graph.calls());
}

async fn conv(w: &Web) -> String {
    sqlx::query_scalar("SELECT id FROM whatsapp_conversations LIMIT 1").fetch_one(w.db.pool()).await.unwrap()
}
