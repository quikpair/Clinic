//! WhatsApp through Quikpair (a stand-in server records what is asked), the test chat, and the name of a shared phone.

mod common;

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::{Json, Router};
use clinicflow_domain::whatsapp::sign_quikpair;
use clinicflow_store::now_ms;
use common::Web;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const MODULES: &str = "booking,reception,billing,whatsapp";
const KEY: &str = "qk_live_abc";

type Seen = Arc<Mutex<Vec<(String, Value)>>>;

/// Quikpair: one number, one key.
async fn stand_in(seen: Seen) -> String {
    async fn all(State(seen): State<Seen>, r: Request) -> (StatusCode, Json<Value>) {
        let key = r.headers().get("authorization").and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
        let what = format!("{} {}", r.method(), r.uri().path());
        let bytes = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        // A file comes as a form, not JSON: keep how it looks.
        let body = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!(String::from_utf8_lossy(&bytes)));
        if key != format!("Bearer {KEY}") {
            return (StatusCode::UNAUTHORIZED, Json(json!({"message": "no"})));
        }
        let endpoints = seen.lock().unwrap().iter().filter(|(w, _)| w == "POST /webhook-endpoints").count();
        let gone = seen.lock().unwrap().iter().filter(|(w, _)| w.starts_with("DELETE /webhook-endpoints")).count();
        seen.lock().unwrap().push((what.clone(), body.clone()));
        let answer = match what.as_str() {
            "GET /account" => {
                json!({"phone_number_id": "pn77", "waba_id": "waba77", "display_phone_number": "+91 95444 46002", "verified_name": "Al Shifa", "quality_rating": "GREEN"})
            }
            "GET /webhook-endpoints" if endpoints > gone => {
                json!({"data": [{"id": "we1", "url": "https://clinic.example/webhooks/quikpair/pn77"}, {"id": "we9", "url": "https://other.example"}]})
            }
            "GET /webhook-endpoints" => json!({"data": []}),
            "POST /webhook-endpoints" => json!({"id": "we1", "secret": "whsec_test"}),
            "GET /templates" => {
                json!({"data": [{"name": "cf_payment_received", "language": "en", "category": "UTILITY", "status": "APPROVED", "components": []}]})
            }
            "POST /media" => json!({"id": "med_7", "mime": "application/pdf", "size": 9}),
            "POST /templates/media" => json!({"handle": "4::sample", "format": "DOCUMENT"}),
            "POST /flows" => json!({"meta_flow_id": "flow77", "validation_errors": []}),
            "POST /messages" if body["to"] == "919999999999" => {
                return (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({"error": {"code": "opted_out", "message": "This person stopped messages"}})));
            }
            "POST /messages" => json!({"id": format!("qpm{}", seen.lock().unwrap().len())}),
            _ => json!({}),
        };
        (StatusCode::OK, Json(answer))
    }
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, Router::new().fallback(all).with_state(seen)).await.unwrap() });
    at
}

async fn news(w: &Web, number: &str, secret: &str, at: i64, v: &Value) -> (u16, Value) {
    let b = serde_json::to_vec(v).unwrap();
    let r =
        w.http.post(format!("{}/webhooks/quikpair/{number}", w.at)).header("x-quikpair-signature", sign_quikpair(secret, &b, at)).body(b).send().await.unwrap();
    (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn through_quikpair() {
    let seen: Seen = Default::default();
    let w = Web::start_with("quikpair", MODULES, Some(stand_in(seen.clone()).await)).await;
    let owner = w.sign_in("owner@demo", "demo1234").await;
    let desk = w.sign_in("reception@demo", "demo1234").await;
    let asked = |what: &str| seen.lock().unwrap().iter().filter(|(x, _)| x == what).map(|(_, b)| b.clone()).collect::<Vec<_>>();

    // The key is checked at Quikpair; the desk may not connect a number.
    assert_eq!(w.call(&desk, "/whatsapp/quikpair", Some(json!({"key": KEY}))).await.0, 403);
    let (code, v) = w.call(&owner, "/whatsapp/quikpair", Some(json!({"key": "wrong"}))).await;
    assert!(code >= 400 && v.to_string().contains("does not know this API key"), "{code} {v}");
    assert_eq!(w.data(&owner, "/whatsapp/numbers", None).await, json!([]));

    let n = w.data(&owner, "/whatsapp/quikpair", Some(json!({"key": format!(" {KEY} ")}))).await;
    assert_eq!((n["provider"].as_str(), n["display_phone_number"].as_str()), (Some("quikpair"), Some("+91 95444 46002")));
    assert_eq!(asked("POST /webhook-endpoints")[0]["url"], "https://clinic.example/webhooks/quikpair/pn77");
    // Nothing of it reached Meta, and the key is nowhere to be read.
    assert!(w.graph.calls().is_empty(), "{:?}", w.graph.calls());
    assert!(!w.data(&owner, "/whatsapp/numbers", None).await.to_string().contains(KEY));
    let kept: (String, String) =
        sqlx::query_as("SELECT access_token_sealed, webhook_secret_sealed FROM whatsapp_business_accounts").fetch_one(w.db.pool()).await.unwrap();
    assert!(!kept.0.contains(KEY) && !kept.1.contains("whsec"));
    let list = w.data(&owner, "/whatsapp/templates", None).await;
    assert!(list["rows"].as_array().unwrap().iter().any(|r| r["status"] == "approved"), "{list}");
    // Pasting the key again replaces the endpoint instead of adding a second.
    w.data(&owner, "/whatsapp/quikpair", Some(json!({"key": KEY}))).await;
    assert_eq!((asked("DELETE /webhook-endpoints/we1").len(), asked("DELETE /webhook-endpoints/we9").len()), (1, 0));
    assert_eq!(w.data(&owner, "/whatsapp/numbers", None).await.as_array().unwrap().len(), 1);

    // A patient writes: only a fresh, signed message about this number counts, and only once.
    let now = now_ms() / 1000;
    let hi = json!({"id": "e1", "event": "message.received", "created_at": "2026-12-24T10:00:00Z", "data": {"message": {
        "wamid": "wamid.1", "from": "+91 98000 00001", "name": "Ravi", "phone_number_id": "pn77", "type": "text", "text": {"body": "Hi"}, "sent_at": "2026-12-24T10:00:00+00:00"}}});
    assert_eq!(news(&w, "pn77", "whsec_other", now, &hi).await.0, 401);
    assert_eq!(news(&w, "pn77", "whsec_test", now - 600, &hi).await.0, 401);
    assert_eq!(news(&w, "pn00", "whsec_test", now, &hi).await.0, 401);
    assert_eq!(news(&w, "pn77", "whsec_test", now, &hi).await, (200, json!({"stored": 1})));
    assert_eq!(news(&w, "pn77", "whsec_test", now, &hi).await.1["stored"], 0);
    let mut other = hi.clone();
    other["data"]["message"]["phone_number_id"] = json!("pn88");
    other["data"]["message"]["wamid"] = json!("wamid.2");
    assert_eq!(news(&w, "pn77", "whsec_test", now, &other).await.1["stored"], 0);
    w.whatsapp.process_inbox(&w.db).await.unwrap();
    w.whatsapp.run_outbox(&w.db).await.unwrap();
    let sent = asked("POST /messages");
    assert!(!sent.is_empty() && sent[0]["to"] == "919800000001" && sent[0]["type"].is_string(), "{sent:?}");
    assert!(w.graph.calls().is_empty());

    // Delivery news finds the message by Quikpair's number; "skipped" is a failure with its reason.
    let id: String =
        sqlx::query_scalar("SELECT wamid FROM whatsapp_messages WHERE direction = 'out' AND wamid LIKE 'qpm%' LIMIT 1").fetch_one(w.db.pool()).await.unwrap();
    let st = json!({"id": "e2", "event": "message.status", "created_at": "2026-12-24T10:00:05Z", "data": {"message": {"id": id, "status": "skipped", "skip_reason": "opted out", "to": "919800000001"}}});
    assert_eq!(news(&w, "pn77", "whsec_test", now, &st).await.1["stored"], 1);
    w.whatsapp.process_inbox(&w.db).await.unwrap();
    let got: (String, Option<String>) =
        sqlx::query_as(&w.db.sql("SELECT status, error FROM whatsapp_messages WHERE wamid = ?")).bind(&id).fetch_one(w.db.pool()).await.unwrap();
    assert_eq!(got, ("failed".into(), Some("opted out".into())));

    // Booking forms: made in Quikpair with a secret, which signs the questions it passes on.
    let steps = w.data(&owner, "/admin/booking-steps", None).await["form"]["draft"].clone();
    w.data(&owner, "/admin/booking-steps", Some(json!({"steps": steps, "publish": true}))).await;
    w.whatsapp.run_outbox(&w.db).await.unwrap();
    let flow = asked("POST /flows").pop().expect("a form is made in Quikpair");
    assert_eq!(flow["data_url"], "https://clinic.example/webhooks/quikpair/pn77/flows");
    let mut book = hi.clone();
    book["data"]["message"]["wamid"] = json!("wamid.3");
    book["data"]["message"]["text"]["body"] = json!("book");
    news(&w, "pn77", "whsec_test", now, &book).await;
    w.whatsapp.process_inbox(&w.db).await.unwrap();
    w.whatsapp.run_outbox(&w.db).await.unwrap();
    let button = asked("POST /messages").pop().unwrap()["interactive"]["action"]["parameters"].clone();
    assert_eq!(button["flow_id"], "flow77", "{button}");
    let ping = serde_json::to_vec(&json!({"action": "ping"})).unwrap();
    let at = format!("{}/webhooks/quikpair/pn77/flows", w.at);
    let bad = w.http.post(&at).header("x-quikpair-signature", sign_quikpair("whsec_test", &ping, now)).body(ping.clone()).send().await.unwrap();
    assert_eq!(bad.status(), 401);
    let secret = flow["data_secret"].as_str().unwrap();
    for (ask, code, has) in [
        (json!({"action": "ping"}), 200, "active"),
        (json!({"action": "INIT", "flow_token": button["flow_token"]}), 200, "screen"),
        (json!({"action": "INIT", "flow_token": "made-up"}), 410, "form_closed"),
    ] {
        let b = serde_json::to_vec(&ask).unwrap();
        let r = w.http.post(&at).header("x-quikpair-signature", sign_quikpair(secret, &b, now)).body(b).send().await.unwrap();
        let (got, text) = (r.status().as_u16(), r.text().await.unwrap());
        assert!(got == code && text.contains(has), "{ask}: {got} {text}");
    }

    // Files: the sample a template with a document needs, then a real prescription.
    w.data(&owner, "/whatsapp/templates", Some(json!({}))).await;
    assert!(asked("POST /templates").iter().any(|t| t.to_string().contains("4::sample")), "the sample's handle goes with its template");
    let visit: String =
        sqlx::query_scalar("SELECT encounter_id FROM prescriptions WHERE issued_at IS NOT NULL ORDER BY id LIMIT 1").fetch_one(w.db.pool()).await.unwrap();
    let q = w.db.sql("UPDATE patients SET phone_e164 = '+919800000005' WHERE id = (SELECT patient_id FROM encounters WHERE id = ?)");
    sqlx::query(&q).bind(&visit).execute(w.db.pool()).await.unwrap();
    clinicflow_store::repo::prescription::send(&w.db, &visit, "u1").await.unwrap();
    w.whatsapp.run_outbox(&w.db).await.unwrap();
    let file = asked("POST /media").pop().expect("the paper is handed over");
    assert!(file.as_str().unwrap().contains("%PDF") && file.as_str().unwrap().contains("name=\"file\"; filename="), "{file}");
    let paper = asked("POST /messages").pop().unwrap();
    assert_eq!(
        (paper["to"].as_str(), &paper["template"]["components"][0]["parameters"][0]["document"]["id"]),
        (Some("919800000005"), &json!("med_7")),
        "{paper}"
    );

    // Leaving: Quikpair stops sending news here, and what still comes is refused.
    let r = w.http.delete(format!("{}/api/whatsapp/numbers/{}", w.at, n["id"].as_str().unwrap())).bearer_auth(&owner).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(asked("DELETE /webhook-endpoints/we1").len(), 2);
    assert_eq!(news(&w, "pn77", "whsec_test", now, &hi).await.0, 401);
}

#[tokio::test]
async fn test_chat_and_family_name() {
    let w = Web::start("testchat", MODULES).await;
    let owner = w.sign_in("owner@demo", "demo1234").await;
    let desk = w.sign_in("reception@demo", "demo1234").await;
    let n = w.data(&owner, "/whatsapp/onboarding/complete", Some(json!({"code": "demo", "waba_id": "waba1", "phone_number_id": "pn1"}))).await;
    let say = |text: &str, reply: Option<&str>| json!({"number_id": n["id"], "from": "919800000009", "name": "Meera", "text": text, "reply_id": reply});
    assert_eq!(w.call(&desk, "/whatsapp/simulator", Some(say("Hi", None))).await.0, 403);
    assert_eq!(w.call(&owner, "/whatsapp/simulator", Some(json!({"number_id": n["id"], "from": "12", "text": "Hi"}))).await.0, 422);
    // The bot answers in the same call, and its buttons can be tapped.
    let v = w.data(&owner, "/whatsapp/simulator", Some(say("Hi", None))).await;
    let msgs = v["messages"].as_array().unwrap();
    assert_eq!((msgs[0]["direction"].as_str(), msgs[0]["body"].as_str()), (Some("in"), Some("Hi")));
    assert!(msgs.len() > 1 && msgs[1]["direction"] == "out", "{v}");
    let tap = &v["choices"][0];
    let next = w.data(&owner, "/whatsapp/simulator", Some(say(tap["title"].as_str().unwrap(), tap["id"].as_str()))).await;
    assert!(next["messages"].as_array().unwrap().len() > msgs.len() + 1, "{next}");
    // A key cannot be tried on a server in test mode.
    let (code, said) = w.call(&owner, "/whatsapp/quikpair", Some(json!({"key": "x"}))).await;
    assert!(code >= 400 && said.to_string().contains("test mode"), "{said}");

    // A name for a phone that two people share, shown for both; empty takes it away.
    let mut ids = vec![];
    for name in ["Ayesha Khan", "Imran Khan"] {
        ids.push(w.data(&desk, "/patients", Some(json!({"name": name, "phone": "9811111111", "confirm_new": true}))).await["id"].as_str().unwrap().to_owned());
    }
    for name in ["Khan famly", "Khan family"] {
        w.data(&desk, &format!("/patients/{}/family-name", ids[0]), Some(json!({"name": name}))).await;
    }
    assert_eq!(w.data(&desk, &format!("/patients/{}/record", ids[1]), None).await["phone_label"], "Khan family");
    let found = w.data(&desk, "/patients?phone=9811111111", None).await;
    assert!(found.as_array().unwrap().iter().all(|c| c["phone_label"] == "Khan family") && found.as_array().unwrap().len() == 2, "{found}");
    w.data(&desk, &format!("/patients/{}/family-name", ids[1]), Some(json!({"name": " "}))).await;
    assert_eq!(w.data(&desk, &format!("/patients/{}/record", ids[0]), None).await["phone_label"], Value::Null);
    let doctor = w.sign_in("lab@demo", "demo1234").await;
    assert_eq!(w.call(&doctor, &format!("/patients/{}/family-name", ids[0]), Some(json!({"name": "x"}))).await.0, 403);
}
