//! WhatsApp end to end against the fake Meta Graph: Embedded Signup with coexistence, signed webhooks into the
//! tenant inbox, the bot, echoes from the phone app, history and contacts, staff replies, the outbox worker.

use clinicflow_domain::whatsapp::sign;
use clinicflow_notify::whatsapp::{Complete, WaError, WhatsApp};
use clinicflow_notify::{Config, FakeGraph};
use clinicflow_store::repo::whatsapp as wa;
use clinicflow_store::{Db, Sealer, Tenants, now_ms};
use serde_json::{Value, json};
use std::sync::Arc;

struct World {
    wa: WhatsApp,
    graph: Arc<FakeGraph>,
    tenants: Tenants,
    _dir: Dir,
}

struct Dir(std::path::PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn world(refuse_sync: bool) -> World {
    let p = std::env::temp_dir().join(format!("cf-wa-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&p).unwrap();
    let url = |n: &'static str| clinicflow_store::testing::database_url(&p, n);
    let control = Db::connect(&url("control").await.unwrap(), "cloud").await.unwrap();
    control.migrate_control().await.unwrap();
    let tenants = Tenants::new(control, Sealer::from_base64(&Sealer::generate_base64()).unwrap());
    tenants.create("alshifa", "Al Shifa", &url("alshifa").await.unwrap(), "booking,billing,whatsapp", 1).await.unwrap();
    tenants.create("care", "Care Clinic", &url("care").await.unwrap(), "booking,whatsapp", 1).await.unwrap();
    tenants.create("nowa", "No WhatsApp", &url("nowa").await.unwrap(), "booking", 1).await.unwrap();
    let graph = Arc::new(FakeGraph { refuse_sync, ..Default::default() });
    World { wa: WhatsApp::new(Config::fake(), graph.clone(), tenants.clone()), graph, tenants, _dir: Dir(p) }
}

fn body(field: &str, value: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"object":"whatsapp_business_account","entry":[{"id":"waba1","changes":[{"field":field,"value":value}]}]})).unwrap()
}

async fn post(w: &World, b: &[u8]) -> usize {
    w.wa.receive(b, Some(&sign("fake-secret", b))).await.unwrap()
}

fn text_msg(pn: &str, wamid: &str, from: &str, text: &str) -> Vec<u8> {
    body(
        "messages",
        json!({"metadata":{"phone_number_id":pn},"contacts":[{"wa_id":from,"profile":{"name":"Sreejith"}}],"messages":[{"id":wamid,"from":from,"timestamp":(now_ms()/1000).to_string(),"type":"text","text":{"body":text}}]}),
    )
}

#[tokio::test]
async fn coexistence_signup_and_webhooks() {
    let w = world(false).await;
    let t = w.tenants.by_slug("alshifa").await.unwrap();
    let db = w.tenants.db(&t).await.unwrap();

    // Coexistence: the popup gives only the business account; the number on the phone app is found and NOT registered.
    let n =
        w.wa.complete(
            &t,
            &Complete { code: "abc".into(), waba_id: "waba1".into(), phone_number_id: None, business_id: Some("biz1".into()), pin: None, coexistence: true },
        )
        .await
        .unwrap();
    assert_eq!(n.phone_number_id, "waba1-app");
    assert!(n.is_coexistence());
    assert_eq!(n.display_phone_number, "+91 95444 46002");
    let calls = w.graph.calls();
    assert!(calls.contains(&"exchange_code abc".to_string()));
    assert!(calls.iter().any(|c| c.starts_with("subscribe_app waba1")));
    assert!(!calls.iter().any(|c| c.starts_with("register")), "coexistence numbers are not registered: {calls:?}");
    // The token is sealed in the database, never stored in plain text.
    let sealed = wa::sealed_token(&db, &n.whatsapp_business_account_id).await.unwrap();
    assert!(!sealed.contains("token-for-abc"));
    assert_eq!(w.tenants.sealer().open(&sealed).unwrap(), "token-for-abc");

    // The plan allows one number.
    let again =
        w.wa.complete(
            &t,
            &Complete { code: "x".into(), waba_id: "waba9".into(), phone_number_id: Some("pn9".into()), business_id: None, pin: None, coexistence: false },
        )
        .await;
    assert!(matches!(again, Err(WaError::Limit(1))));
    // Another tenant cannot connect the same business account.
    let care = w.tenants.by_slug("care").await.unwrap();
    let stolen =
        w.wa.complete(
            &care,
            &Complete { code: "y".into(), waba_id: "waba1".into(), phone_number_id: Some("other".into()), business_id: None, pin: None, coexistence: false },
        )
        .await;
    assert!(matches!(stolen, Err(WaError::Conflict(_))));
    // A tenant without the WhatsApp module cannot connect.
    let nowa = w.tenants.by_slug("nowa").await.unwrap();
    assert!(matches!(
        w.wa.complete(&nowa, &Complete { code: "z".into(), waba_id: "w".into(), phone_number_id: None, business_id: None, pin: None, coexistence: true }).await,
        Err(WaError::Forbidden(_))
    ));

    // The outbox asks Meta once for contacts and history.
    w.wa.run_outbox(&db).await.unwrap();
    let calls = w.graph.calls();
    assert!(calls.contains(&"request_sync waba1-app smb_app_state_sync".to_string()));
    assert!(calls.contains(&"request_sync waba1-app history".to_string()));
    let n = wa::number_by_id(&db, &n.id).await.unwrap();
    assert!(n.contacts_sync_requested_at.is_some() && n.history_sync_requested_at.is_some());

    // Webhooks: a bad signature is refused; a patient says hi; Meta retries the same message.
    let hi = text_msg("waba1-app", "wamid.1", "919800000001", "Hi");
    assert!(matches!(w.wa.receive(&hi, Some("sha256=00")).await, Err(WaError::BadSignature)));
    assert_eq!(post(&w, &hi).await, 1);
    assert_eq!(post(&w, &hi).await, 0, "retries are stored once");
    // A webhook for a number nobody connected is ignored.
    assert_eq!(post(&w, &text_msg("unknown-pn", "wamid.x", "1", "Hi")).await, 0);
    w.wa.process_inbox(&db).await.unwrap();
    let conv = wa::conversation(&db, &n.id, "919800000001", "bot").await.unwrap();
    assert_eq!(conv.contact_name.as_deref(), Some("Sreejith"));
    let msgs = wa::messages(&db, &conv.id, 10).await.unwrap();
    assert_eq!(msgs.len(), 2, "the patient's Hi and the bot's welcome menu");
    assert_eq!(msgs[1].source, "bot");
    assert_eq!(msgs[1].status, "queued");
    w.wa.run_outbox(&db).await.unwrap();
    let msgs = wa::messages(&db, &conv.id, 10).await.unwrap();
    assert_eq!(msgs[1].status, "sent");
    assert!(w.graph.calls().iter().any(|c| c == "send waba1-app 919800000001 interactive"));

    // Delivery status moves forward only.
    let wamid = msgs[1].wamid.clone().unwrap();
    for st in ["read", "delivered"] {
        post(&w, &body("messages", json!({"metadata":{"phone_number_id":"waba1-app"},"statuses":[{"id":wamid,"status":st,"timestamp":"1"}]}))).await;
    }
    w.wa.process_inbox(&db).await.unwrap();
    assert_eq!(wa::messages(&db, &conv.id, 10).await.unwrap()[1].status, "read");

    // Staff reply from the WhatsApp Business app on the phone: stored as "From the phone", the bot goes quiet.
    let echo = body(
        "smb_message_echoes",
        json!({"metadata":{"phone_number_id":"waba1-app"},"message_echoes":[{"id":"wamid.e1","from":"919544446002","to":"919800000001","timestamp":(now_ms()/1000).to_string(),"type":"text","text":{"body":"Doctor is in till 1 pm"}}]}),
    );
    post(&w, &echo).await;
    w.wa.process_inbox(&db).await.unwrap();
    let conv = wa::conversation_by_id(&db, &conv.id).await.unwrap();
    assert!(conv.bot_paused_until.unwrap() > now_ms() + 3 * 3_600_000);
    let sends_before = w.graph.calls().iter().filter(|c| c.starts_with("send")).count();
    post(&w, &text_msg("waba1-app", "wamid.2", "919800000001", "hello")).await;
    w.wa.process_inbox(&db).await.unwrap();
    w.wa.run_outbox(&db).await.unwrap();
    assert_eq!(w.graph.calls().iter().filter(|c| c.starts_with("send")).count(), sends_before, "bot stays quiet while staff handle the chat on the phone");

    // "#bot" typed on the phone hands the chat back.
    let back = body(
        "smb_message_echoes",
        json!({"metadata":{"phone_number_id":"waba1-app"},"message_echoes":[{"id":"wamid.e2","from":"919544446002","to":"919800000001","timestamp":"1","type":"text","text":{"body":"#bot"}}]}),
    );
    post(&w, &back).await;
    w.wa.process_inbox(&db).await.unwrap();
    assert!(wa::conversation_by_id(&db, &conv.id).await.unwrap().bot_paused_until.is_none());

    // Old chats from the phone arrive closed, at their own time; contacts fill names.
    let hist = body(
        "history",
        json!({"metadata":{"phone_number_id":"waba1-app"},"history":[{"metadata":{"progress":100},"threads":[{"id":"919800000002","messages":[
        {"id":"wamid.h1","from":"919800000002","timestamp":"1766000000","type":"text","text":{"body":"Is the doctor in today?"}},
        {"id":"wamid.h2","from":"919544446002","timestamp":"1766000060","type":"text","text":{"body":"Yes"}}]}]}]}),
    );
    post(&w, &hist).await;
    let contacts = body(
        "smb_app_state_sync",
        json!({"metadata":{"phone_number_id":"waba1-app"},"state_sync":[{"type":"contact","action":"add","contact":{"full_name":"Abdul Salam","phone_number":"919800000002"}}]}),
    );
    post(&w, &contacts).await;
    w.wa.process_inbox(&db).await.unwrap();
    let old = wa::conversation(&db, &n.id, "919800000002", "bot").await.unwrap();
    assert_eq!(old.state, "closed");
    assert_eq!(old.contact_name.as_deref(), Some("Abdul Salam"));
    assert_eq!(old.last_inbound_at, Some(1_766_000_000_000));
    let hm = wa::messages(&db, &old.id, 10).await.unwrap();
    assert_eq!(hm.len(), 2);
    assert!(hm.iter().all(|m| m.source == "history"));
    let n = wa::number_by_id(&db, &n.id).await.unwrap();
    assert!(n.history_synced_at.is_some() && n.contacts_synced_at.is_some());

    // Staff reply from ClinicFlow: fine within 24 hours, refused for the old chat.
    w.wa.reply(&db, &conv.id, "Please come at 11", "user1").await.unwrap();
    assert!(matches!(w.wa.reply(&db, &old.id, "Hello", "user1").await, Err(WaError::Conflict(_))));
    w.wa.run_outbox(&db).await.unwrap();
    let last = wa::messages(&db, &conv.id, 20).await.unwrap().pop().unwrap();
    assert_eq!((last.source.as_str(), last.status.as_str()), ("staff", "sent"));

    // Asking for staff hands the chat over and tells everyone at reception.
    assert!(clinicflow_store::repo::demo::seed(&db).await.unwrap());
    w.wa.set_state(&db, &conv.id, "bot").await.unwrap();
    post(&w, &text_msg("waba1-app", "wamid.3", "919800000001", "staff")).await;
    w.wa.process_inbox(&db).await.unwrap();
    assert_eq!(wa::conversation_by_id(&db, &conv.id).await.unwrap().state, "human");
    let (_, reception) = clinicflow_store::repo::auth::login(&db, "reception@demo", clinicflow_store::repo::demo::PASSWORD, "t").await.unwrap();
    let bell = clinicflow_store::repo::notifications::for_user(&db, &reception.id, 20).await.unwrap();
    assert!(bell.iter().any(|n| n.kind == "whatsapp.handover"), "{bell:?}");
}

#[tokio::test]
async fn new_number_is_registered_and_late_sync_is_recorded() {
    let w = world(true).await;
    let t = w.tenants.by_slug("care").await.unwrap();
    let db = w.tenants.db(&t).await.unwrap();
    let n =
        w.wa.complete(
            &t,
            &Complete {
                code: "c1".into(),
                waba_id: "wabaC".into(),
                phone_number_id: Some("pnC".into()),
                business_id: None,
                pin: Some("123456".into()),
                coexistence: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(n.onboarding_type, "new");
    assert!(w.graph.calls().contains(&"register pnC".to_string()));
    assert!(
        w.wa.complete(&t, &Complete { code: "bad".into(), waba_id: "w".into(), phone_number_id: None, business_id: None, pin: None, coexistence: false })
            .await
            .is_err()
    );
    w.wa.disconnect(&t, &n.id).await.unwrap();
    assert!(w.tenants.wa_tenant("pnC").await.unwrap().is_none());

    // Coexistence where Meta refuses the sync (window passed): the reason is saved on the number, not retried.
    let n2 =
        w.wa.complete(
            &t,
            &Complete { code: "c2".into(), waba_id: "wabaD".into(), phone_number_id: Some("pnD".into()), business_id: None, pin: None, coexistence: true },
        )
        .await
        .unwrap();
    w.wa.run_outbox(&db).await.unwrap();
    let n2 = wa::number_by_id(&db, &n2.id).await.unwrap();
    assert_eq!(n2.sync_error.as_deref(), Some("Sync window has passed"));
    assert!(n2.history_sync_requested_at.is_none());
    assert_eq!(w.wa.run_outbox(&db).await.unwrap(), 0, "not retried");
}

#[tokio::test]
async fn subscription_check() {
    let w = world(false).await;
    assert_eq!(w.wa.verify_subscription(Some("subscribe"), Some("fake-verify"), Some("123")), Some("123".into()));
    assert_eq!(w.wa.verify_subscription(Some("subscribe"), Some("nope"), Some("123")), None);
}
