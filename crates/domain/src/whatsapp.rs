//! WhatsApp Cloud API rules with no I/O: webhook signature, subscription check, payload parsing (including the
//! coexistence webhooks `smb_message_echoes`, `history`, `smb_app_state_sync`) and the coexistence rules.
//! Same behaviour as today's ClinicFlow (doc 16).

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Typing this in the WhatsApp Business app hands a chat back to the bot.
pub const HAND_BACK: &str = "#bot";
/// Free text is allowed only this long after the patient's last message; after that, templates only.
pub const SERVICE_WINDOW_MS: i64 = 24 * 3600 * 1000;
/// Meta accepts the one-time contacts and history sync only this long after signup.
pub const SYNC_WINDOW_MS: i64 = 24 * 3600 * 1000;

/// Check `X-Hub-Signature-256: sha256=<hex>` against the raw body, in constant time.
pub fn verify_signature(app_secret: &str, body: &[u8], header: Option<&str>) -> bool {
    let Some(sig) = header.and_then(|h| h.strip_prefix("sha256=")) else { return false };
    let Ok(expected) = hex::decode(sig.trim()) else { return false };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(app_secret.as_bytes()) else { return false };
    mac.update(body);
    mac.verify_slice(&expected).is_ok()
}

/// The value for `X-Hub-Signature-256` (used by tests and the fake driver).
pub fn sign(app_secret: &str, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(app_secret.as_bytes()).expect("any key length");
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

/// Meta's `GET` subscription check: the challenge to echo back, or `None` (403).
pub fn verify_subscription(mode: Option<&str>, token: Option<&str>, challenge: Option<&str>, verify_token: &str) -> Option<String> {
    if verify_token.is_empty() || mode != Some("subscribe") || token != Some(verify_token) {
        return None;
    }
    challenge.map(str::to_owned)
}

/// What a message says, whatever its type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Content {
    pub kind: String,
    pub text: Option<String>,
    /// Reply id of a tapped button or list row.
    pub reply_id: Option<String>,
}

impl Content {
    pub fn of(msg: &Value) -> Content {
        let kind = msg["type"].as_str().unwrap_or("unknown").to_owned();
        let s = |v: &Value| v.as_str().map(str::to_owned);
        let (text, reply_id) = match kind.as_str() {
            "text" => (s(&msg["text"]["body"]), None),
            "button" => (s(&msg["button"]["text"]), s(&msg["button"]["payload"])),
            "interactive" => {
                let i = &msg["interactive"];
                if i["button_reply"].is_object() {
                    (s(&i["button_reply"]["title"]), s(&i["button_reply"]["id"]))
                } else if i["list_reply"].is_object() {
                    (s(&i["list_reply"]["title"]), s(&i["list_reply"]["id"]))
                } else {
                    (Some("[form reply]".into()), None)
                }
            }
            "image" | "video" | "document" => (s(&msg[&kind]["caption"]).or_else(|| Some(format!("[{kind}]"))), None),
            "location" => (Some("[location]".into()), None),
            other => (Some(format!("[{other}]")), None),
        };
        Content { kind, text, reply_id }
    }
}

/// One thing a webhook told us, routed by the receiving number.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// A patient wrote to the clinic.
    Message { phone_number_id: String, wamid: String, from: String, profile_name: Option<String>, ts: i64, content: Content, raw: Value },
    /// Delivery news for something we sent.
    Status { phone_number_id: String, wamid: String, status: String, ts: i64, error: Option<String> },
    /// Coexistence: staff replied from the WhatsApp Business app on the phone.
    Echo { phone_number_id: String, wamid: String, to: String, ts: i64, content: Content, raw: Value },
    /// Coexistence: a chunk of old chats shared at signup.
    History { phone_number_id: String, progress: i64, chunk: Value },
    /// Coexistence: names from the phone's contacts.
    Contacts { phone_number_id: String, items: Vec<Value> },
}

impl Event {
    pub fn phone_number_id(&self) -> &str {
        match self {
            Event::Message { phone_number_id, .. }
            | Event::Status { phone_number_id, .. }
            | Event::Echo { phone_number_id, .. }
            | Event::History { phone_number_id, .. }
            | Event::Contacts { phone_number_id, .. } => phone_number_id,
        }
    }

    /// A key that is the same when Meta sends the same thing again, so retries are stored once.
    pub fn dedupe_key(&self) -> String {
        match self {
            Event::Message { wamid, .. } => format!("msg:{wamid}"),
            Event::Status { wamid, status, .. } => format!("status:{wamid}:{status}"),
            Event::Echo { wamid, .. } => format!("echo:{wamid}"),
            Event::History { phone_number_id, chunk, .. } => format!("history:{}", digest(phone_number_id, chunk)),
            Event::Contacts { phone_number_id, items } => format!("contacts:{}", digest(phone_number_id, &Value::from(items.clone()))),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Event::Message { .. } => "message",
            Event::Status { .. } => "status",
            Event::Echo { .. } => "echo",
            Event::History { .. } => "history",
            Event::Contacts { .. } => "contacts",
        }
    }
}

fn digest(number: &str, v: &Value) -> String {
    let mut h = Sha256::new();
    h.update(number.as_bytes());
    h.update(v.to_string().as_bytes());
    hex::encode(&h.finalize()[..16])
}

fn ts(v: &Value) -> i64 {
    v.as_str().and_then(|s| s.parse::<i64>().ok()).or_else(|| v.as_i64()).unwrap_or(0) * 1000
}

/// Read a webhook body into events. Unknown fields are skipped, never an error: Meta adds fields over time.
pub fn parse_webhook(body: &Value) -> Vec<Event> {
    let mut out = Vec::new();
    for entry in body["entry"].as_array().into_iter().flatten() {
        for change in entry["changes"].as_array().into_iter().flatten() {
            let field = change["field"].as_str().unwrap_or_default();
            let v = &change["value"];
            let pn = v["metadata"]["phone_number_id"].as_str().unwrap_or_default().to_owned();
            if pn.is_empty() {
                continue;
            }
            match field {
                "messages" => {
                    let name_of = |wa: &str| {
                        v["contacts"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find(|c| c["wa_id"].as_str() == Some(wa))
                            .and_then(|c| c["profile"]["name"].as_str())
                            .map(str::to_owned)
                    };
                    for m in v["messages"].as_array().into_iter().flatten() {
                        let (Some(id), Some(from)) = (m["id"].as_str(), m["from"].as_str()) else { continue };
                        out.push(Event::Message {
                            phone_number_id: pn.clone(),
                            wamid: id.into(),
                            from: from.into(),
                            profile_name: name_of(from),
                            ts: ts(&m["timestamp"]),
                            content: Content::of(m),
                            raw: m.clone(),
                        });
                    }
                    for s in v["statuses"].as_array().into_iter().flatten() {
                        let (Some(id), Some(st)) = (s["id"].as_str(), s["status"].as_str()) else { continue };
                        out.push(Event::Status {
                            phone_number_id: pn.clone(),
                            wamid: id.into(),
                            status: st.into(),
                            ts: ts(&s["timestamp"]),
                            error: s["errors"][0]["title"].as_str().map(str::to_owned),
                        });
                    }
                }
                "smb_message_echoes" => {
                    for m in v["message_echoes"].as_array().into_iter().flatten() {
                        let (Some(id), Some(to)) = (m["id"].as_str(), m["to"].as_str()) else { continue };
                        out.push(Event::Echo {
                            phone_number_id: pn.clone(),
                            wamid: id.into(),
                            to: to.into(),
                            ts: ts(&m["timestamp"]),
                            content: Content::of(m),
                            raw: m.clone(),
                        });
                    }
                }
                "history" => {
                    for chunk in v["history"].as_array().into_iter().flatten() {
                        out.push(Event::History {
                            phone_number_id: pn.clone(),
                            progress: chunk["metadata"]["progress"].as_i64().unwrap_or(0),
                            chunk: chunk.clone(),
                        });
                    }
                }
                "smb_app_state_sync" => {
                    let items: Vec<Value> = v["state_sync"].as_array().cloned().unwrap_or_default();
                    if !items.is_empty() {
                        out.push(Event::Contacts { phone_number_id: pn.clone(), items });
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// A message from the old-chats history, ready to store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryMessage {
    pub wa_id: String,
    pub wamid: String,
    pub inbound: bool,
    pub ts: i64,
    pub content: Content,
}

pub fn history_messages(chunk: &Value) -> Vec<HistoryMessage> {
    let mut out = Vec::new();
    for thread in chunk["threads"].as_array().into_iter().flatten() {
        let Some(wa_id) = thread["id"].as_str().filter(|s| !s.is_empty()) else { continue };
        for m in thread["messages"].as_array().into_iter().flatten() {
            let Some(id) = m["id"].as_str().filter(|s| !s.is_empty()) else { continue };
            out.push(HistoryMessage {
                wa_id: wa_id.into(),
                wamid: id.into(),
                inbound: m["from"].as_str() == Some(wa_id),
                ts: ts(&m["timestamp"]),
                content: Content::of(m),
            });
        }
    }
    out
}

/// A contact name from the phone, ready to fill a chat with no name.
pub fn contact_names(items: &[Value]) -> Vec<(String, String)> {
    items
        .iter()
        .filter(|i| i["type"].as_str() == Some("contact") && i["action"].as_str().unwrap_or("add") != "remove")
        .filter_map(|i| {
            let phone: String = i["contact"]["phone_number"].as_str()?.chars().filter(char::is_ascii_digit).collect();
            let name = i["contact"]["full_name"].as_str().or_else(|| i["contact"]["first_name"].as_str())?.trim();
            (!phone.is_empty() && !name.is_empty()).then(|| (phone, name.chars().take(160).collect()))
        })
        .collect()
}

pub fn is_hand_back(text: Option<&str>) -> bool {
    text.is_some_and(|t| t.trim().eq_ignore_ascii_case(HAND_BACK))
}

/// After staff reply from the phone, the bot keeps quiet until this time (`None` = hand back now).
pub fn bot_pause_after_echo(text: Option<&str>, now_ms: i64, pause_hours: i64) -> Option<i64> {
    (!is_hand_back(text)).then(|| now_ms + pause_hours.max(1) * 3600 * 1000)
}

pub fn bot_may_answer(paused_until_ms: Option<i64>, now_ms: i64) -> bool {
    paused_until_ms.is_none_or(|t| now_ms >= t)
}

/// Free text is allowed within 24 hours of the patient's last message.
pub fn can_send_free_text(last_inbound_ms: Option<i64>, now_ms: i64) -> bool {
    last_inbound_ms.is_some_and(|t| now_ms - t < SERVICE_WINDOW_MS)
}

pub fn sync_window_open(connected_ms: i64, now_ms: i64) -> bool {
    now_ms - connected_ms <= SYNC_WINDOW_MS
}

/// A number in the business account, as `GET /{waba}/phone_numbers` lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountNumber {
    pub id: String,
    pub display_phone_number: String,
    pub is_on_biz_app: bool,
}

/// The number just connected when the popup did not say: the only number in the account, or for coexistence the
/// only one still on the WhatsApp Business app.
pub fn pick_number(numbers: &[AccountNumber], coexistence: bool) -> Result<String, usize> {
    let list: Vec<&AccountNumber> =
        if coexistence && numbers.len() > 1 { numbers.iter().filter(|n| n.is_on_biz_app).collect() } else { numbers.iter().collect() };
    match list.as_slice() {
        [one] if !one.id.is_empty() => Ok(one.id.clone()),
        other => Err(other.len()),
    }
}

/// How a number was connected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Onboarding {
    /// New number, API only, registered with a PIN.
    New,
    /// Keeps using the WhatsApp Business app; not registered.
    Coexistence,
}

/// The two one-time requests made after a coexistence signup.
pub const COEXISTENCE_SYNCS: [&str; 2] = ["smb_app_state_sync", "history"];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn signature() {
        let body = br#"{"a":1}"#;
        let h = sign("secret", body);
        assert!(verify_signature("secret", body, Some(&h)));
        assert!(!verify_signature("other", body, Some(&h)));
        assert!(!verify_signature("secret", b"{}", Some(&h)));
        assert!(!verify_signature("secret", body, None));
        assert!(!verify_signature("secret", body, Some("sha256=zz")));
    }

    #[test]
    fn subscription() {
        assert_eq!(verify_subscription(Some("subscribe"), Some("t"), Some("42"), "t"), Some("42".into()));
        assert_eq!(verify_subscription(Some("subscribe"), Some("x"), Some("42"), "t"), None);
        assert_eq!(verify_subscription(Some("subscribe"), Some(""), Some("42"), ""), None);
    }

    fn wrap(field: &str, value: Value) -> Value {
        json!({"object":"whatsapp_business_account","entry":[{"id":"waba1","changes":[{"field":field,"value":value}]}]})
    }

    #[test]
    fn parses_messages_and_statuses() {
        let b = wrap(
            "messages",
            json!({
                "metadata":{"phone_number_id":"pn1"},
                "contacts":[{"wa_id":"919800000001","profile":{"name":"Sreejith"}}],
                "messages":[
                    {"id":"wamid.A","from":"919800000001","timestamp":"1766400000","type":"text","text":{"body":"Hi"}},
                    {"id":"wamid.B","from":"919800000001","timestamp":"1766400001","type":"interactive","interactive":{"button_reply":{"id":"3.menu:book","title":"Book"}}}
                ],
                "statuses":[{"id":"wamid.C","status":"read","timestamp":"1766400002"}]
            }),
        );
        let ev = parse_webhook(&b);
        assert_eq!(ev.len(), 3);
        match &ev[0] {
            Event::Message { from, profile_name, content, ts, .. } => {
                assert_eq!(from, "919800000001");
                assert_eq!(profile_name.as_deref(), Some("Sreejith"));
                assert_eq!(content.text.as_deref(), Some("Hi"));
                assert_eq!(*ts, 1_766_400_000_000);
            }
            e => panic!("{e:?}"),
        }
        match &ev[1] {
            Event::Message { content, .. } => assert_eq!(content.reply_id.as_deref(), Some("3.menu:book")),
            e => panic!("{e:?}"),
        }
        assert_eq!(ev[2].dedupe_key(), "status:wamid.C:read");
    }

    #[test]
    fn parses_coexistence_webhooks() {
        let echo = wrap(
            "smb_message_echoes",
            json!({"metadata":{"phone_number_id":"pn1"},"message_echoes":[{"id":"wamid.E","from":"91944","to":"919800000001","timestamp":"1766400100","type":"text","text":{"body":"#bot"}}]}),
        );
        let ev = parse_webhook(&echo);
        assert_eq!(ev[0].kind(), "echo");
        if let Event::Echo { content, to, .. } = &ev[0] {
            assert_eq!(to, "919800000001");
            assert!(is_hand_back(content.text.as_deref()));
        }

        let hist = wrap(
            "history",
            json!({"metadata":{"phone_number_id":"pn1"},"history":[{"metadata":{"phase":0,"chunk_order":1,"progress":100},"threads":[{"id":"919800000001","messages":[
                {"id":"wamid.H1","from":"919800000001","timestamp":"1766000000","type":"text","text":{"body":"Is the doctor in today?"}},
                {"id":"wamid.H2","from":"91944","timestamp":"1766000060","type":"text","text":{"body":"Yes, till 1 pm"}}
            ]}]}]}),
        );
        let ev = parse_webhook(&hist);
        let Event::History { progress, chunk, .. } = &ev[0] else { panic!() };
        assert_eq!(*progress, 100);
        let msgs = history_messages(chunk);
        assert_eq!(msgs.len(), 2);
        assert!(msgs[0].inbound && !msgs[1].inbound);
        assert_eq!(ev[0].dedupe_key(), parse_webhook(&hist)[0].dedupe_key(), "same chunk, same key");

        let contacts = wrap(
            "smb_app_state_sync",
            json!({"metadata":{"phone_number_id":"pn1"},"state_sync":[
                {"type":"contact","action":"add","contact":{"full_name":"Abdul Salam","phone_number":"+91 98000 00002"}},
                {"type":"contact","action":"remove","contact":{"full_name":"Gone","phone_number":"9100"}}
            ]}),
        );
        let Event::Contacts { items, .. } = &parse_webhook(&contacts)[0] else { panic!() };
        assert_eq!(contact_names(items), vec![("919800000002".to_string(), "Abdul Salam".to_string())]);
    }

    #[test]
    fn coexistence_rules() {
        let now = 1_000_000_000;
        assert_eq!(bot_pause_after_echo(Some("Sure, come at 5"), now, 4), Some(now + 4 * 3_600_000));
        assert_eq!(bot_pause_after_echo(Some(" #BOT "), now, 4), None);
        assert!(!bot_may_answer(Some(now + 1), now));
        assert!(bot_may_answer(None, now));
        assert!(can_send_free_text(Some(now - 3_600_000), now));
        assert!(!can_send_free_text(Some(now - SERVICE_WINDOW_MS), now));
        assert!(!can_send_free_text(None, now));
        assert!(sync_window_open(now - 3_600_000, now));
        assert!(!sync_window_open(now - SYNC_WINDOW_MS - 1, now));

        let n = |id: &str, app| AccountNumber { id: id.into(), display_phone_number: String::new(), is_on_biz_app: app };
        assert_eq!(pick_number(&[n("a", false), n("b", true)], true), Ok("b".into()));
        assert_eq!(pick_number(&[n("a", false), n("b", true)], false), Err(2));
        assert_eq!(pick_number(&[], true), Err(0));
    }
}
