//! WhatsApp tables: business accounts, numbers (new or coexistence), webhook inbox, conversations, messages.

use super::lab::{V, insert, update};
use crate::{Db, Result, StoreError, Tx, now_ms};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Number {
    pub id: String,
    pub whatsapp_business_account_id: String,
    pub phone_number_id: String,
    pub display_phone_number: String,
    pub verified_name: Option<String>,
    pub quality_rating: Option<String>,
    pub status: String,
    pub is_active: i64,
    pub onboarding_type: String,
    pub bot_scope: String,
    pub clinic_id: Option<String>,
    pub contacts_sync_requested_at: Option<i64>,
    pub history_sync_requested_at: Option<i64>,
    pub contacts_synced_at: Option<i64>,
    pub history_synced_at: Option<i64>,
    pub last_app_echo_at: Option<i64>,
    pub sync_error: Option<String>,
    pub connected_at: i64,
    pub waba_id: String,
    /// meta | quikpair
    pub provider: String,
}

impl Number {
    pub fn is_coexistence(&self) -> bool {
        self.onboarding_type == "coexistence"
    }
}

const NUM: &str = "SELECT n.id, n.whatsapp_business_account_id, n.phone_number_id, n.display_phone_number, n.verified_name, n.quality_rating, n.status, n.is_active, n.onboarding_type, n.bot_scope, n.clinic_id, \
    n.contacts_sync_requested_at, n.history_sync_requested_at, n.contacts_synced_at, n.history_synced_at, n.last_app_echo_at, n.sync_error, n.connected_at, a.waba_id, a.provider \
    FROM whatsapp_phone_numbers n JOIN whatsapp_business_accounts a ON a.id = n.whatsapp_business_account_id";

pub async fn numbers(db: &Db) -> Result<Vec<Number>> {
    Ok(sqlx::query_as(&format!("{NUM} WHERE n.deleted_at IS NULL ORDER BY n.connected_at")).fetch_all(db.pool()).await?)
}

pub async fn number_by_pn(db: &Db, phone_number_id: &str) -> Result<Option<Number>> {
    Ok(sqlx::query_as(&db.sql(&format!("{NUM} WHERE n.phone_number_id = ?"))).bind(phone_number_id).fetch_optional(db.pool()).await?)
}

pub async fn number_by_id(db: &Db, id: &str) -> Result<Number> {
    sqlx::query_as(&db.sql(&format!("{NUM} WHERE n.id = ?"))).bind(id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)
}

/// The sealed business token of the account a number belongs to.
pub async fn sealed_token(db: &Db, account_id: &str) -> Result<String> {
    sqlx::query_scalar(&db.sql("SELECT access_token_sealed FROM whatsapp_business_accounts WHERE id = ?"))
        .bind(account_id)
        .fetch_optional(db.pool())
        .await?
        .ok_or(StoreError::NotFound)
}

/// The endpoint made in Quikpair for this account and its sealed secret.
pub async fn webhook(db: &Db, waba_id: &str) -> Result<Option<(String, String)>> {
    let q = "SELECT webhook_endpoint_id, webhook_secret_sealed FROM whatsapp_business_accounts WHERE waba_id = ? AND webhook_endpoint_id IS NOT NULL AND webhook_secret_sealed IS NOT NULL";
    Ok(sqlx::query_as(&db.sql(q)).bind(waba_id).fetch_optional(db.pool()).await?)
}

pub async fn keep_webhook(tx: &mut Tx, waba_id: &str, hook: Option<(&str, &str)>) -> Result<()> {
    let q = tx.sql("UPDATE whatsapp_business_accounts SET webhook_endpoint_id = ?, webhook_secret_sealed = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE waba_id = ?");
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&q).bind(hook.map(|h| h.0)).bind(hook.map(|h| h.1)).bind(hlc).bind(dev).bind(waba_id).execute(&mut *tx.tx).await?;
    tx.log("whatsapp_business_accounts", waba_id, "update", &json!({"listening": hook.is_some()})).await
}

pub async fn active_number_count(db: &Db) -> Result<i64> {
    Ok(sqlx::query_scalar("SELECT COUNT(*) FROM whatsapp_phone_numbers WHERE is_active = 1 AND deleted_at IS NULL").fetch_one(db.pool()).await?)
}

/// A message template as Meta last described it.
#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Template {
    pub meta_id: String,
    pub name: String,
    pub language: String,
    pub category: String,
    pub status: String,
    pub reason: Option<String>,
    pub link: Option<String>,
    pub checked_at: i64,
}

pub async fn templates(db: &Db, waba_id: &str) -> Result<Vec<Template>> {
    let q = "SELECT meta_id, name, language, category, status, reason, link, checked_at FROM whatsapp_templates WHERE waba_id = ? AND deleted_at IS NULL ORDER BY name";
    Ok(sqlx::query_as(&db.sql(q)).bind(waba_id).fetch_all(db.pool()).await?)
}

/// Remember what Meta said about an account's templates; those it no longer has are taken off.
pub async fn save_templates(db: &Db, waba_id: &str, list: &[Template]) -> Result<()> {
    let mut tx = db.begin().await?;
    let now = now_ms();
    let q = tx.sql("SELECT id, name, language FROM whatsapp_templates WHERE waba_id = ? AND deleted_at IS NULL");
    let mut old: Vec<(String, String, String)> = sqlx::query_as(&q).bind(waba_id).fetch_all(&mut *tx.tx).await?;
    for t in list {
        let cols = [
            ("meta_id", V::T(Some(&t.meta_id))),
            ("category", V::T(Some(&t.category))),
            ("status", V::T(Some(&t.status))),
            ("reason", V::T(t.reason.as_deref())),
            ("link", V::T(t.link.as_deref())),
            ("checked_at", V::N(Some(now))),
        ];
        match old.iter().position(|o| o.1 == t.name && o.2 == t.language) {
            Some(i) => update(&mut tx, "whatsapp_templates", &old.swap_remove(i).0, &cols).await?,
            None => {
                let mut all = vec![("waba_id", V::T(Some(waba_id))), ("name", V::T(Some(&t.name))), ("language", V::T(Some(&t.language)))];
                all.extend(cols);
                insert(&mut tx, "whatsapp_templates", &clinicflow_domain::new_id(), &all).await?;
            }
        }
    }
    for (id, ..) in old {
        update(&mut tx, "whatsapp_templates", &id, &[("deleted_at", V::N(Some(now)))]).await?;
    }
    tx.commit().await
}

pub struct ConnectRow<'a> {
    pub waba_id: &'a str,
    pub business_id: Option<&'a str>,
    pub token_sealed: String,
    pub provider: &'a str,
    pub via: &'a str,
    pub phone_number_id: &'a str,
    pub display_phone_number: &'a str,
    pub verified_name: Option<&'a str>,
    pub quality_rating: Option<&'a str>,
    pub onboarding_type: &'a str,
    pub clinic_id: Option<String>,
}

/// Save (or refresh) the account and number after a successful connect.
pub async fn save_connection(tx: &mut Tx, c: &ConnectRow<'_>) -> Result<String> {
    let now = now_ms();
    let existing: Option<String> =
        sqlx::query_scalar(&tx.sql("SELECT id FROM whatsapp_business_accounts WHERE waba_id = ?")).bind(c.waba_id).fetch_optional(&mut *tx.tx).await?;
    let account_id = match existing {
        Some(id) => {
            let q = tx.sql("UPDATE whatsapp_business_accounts SET business_id = ?, name = ?, access_token_sealed = ?, provider = ?, status = 'connected', connected_via = ?, subscribed_at = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?");
            let (hlc, dev) = (tx.hlc(), tx.device());
            sqlx::query(&q)
                .bind(c.business_id)
                .bind(c.verified_name)
                .bind(&c.token_sealed)
                .bind(c.provider)
                .bind(c.via)
                .bind(now)
                .bind(hlc)
                .bind(dev)
                .bind(&id)
                .execute(&mut *tx.tx)
                .await?;
            id
        }
        None => {
            let id = clinicflow_domain::new_id();
            let q = tx.sql("INSERT INTO whatsapp_business_accounts (id, waba_id, business_id, name, access_token_sealed, provider, status, connected_via, subscribed_at, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, ?, 'connected', ?, ?, 1, ?, ?)");
            let (hlc, dev) = (tx.hlc(), tx.device());
            sqlx::query(&q)
                .bind(&id)
                .bind(c.waba_id)
                .bind(c.business_id)
                .bind(c.verified_name)
                .bind(&c.token_sealed)
                .bind(c.provider)
                .bind(c.via)
                .bind(now)
                .bind(hlc)
                .bind(dev)
                .execute(&mut *tx.tx)
                .await?;
            id
        }
    };
    // The token itself is never written to the change log.
    tx.log("whatsapp_business_accounts", &account_id, "upsert", &json!({"waba_id": c.waba_id, "via": c.via})).await?;
    let existing: Option<String> = sqlx::query_scalar(&tx.sql("SELECT id FROM whatsapp_phone_numbers WHERE phone_number_id = ?"))
        .bind(c.phone_number_id)
        .fetch_optional(&mut *tx.tx)
        .await?;
    let number_id = match existing {
        Some(id) => {
            let q = tx.sql("UPDATE whatsapp_phone_numbers SET whatsapp_business_account_id = ?, display_phone_number = ?, verified_name = ?, quality_rating = ?, status = 'connected', is_active = 1, onboarding_type = ?, sync_error = NULL, clinic_id = COALESCE(clinic_id, ?), connected_at = ?, deleted_at = NULL, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?");
            let (hlc, dev) = (tx.hlc(), tx.device());
            sqlx::query(&q)
                .bind(&account_id)
                .bind(c.display_phone_number)
                .bind(c.verified_name)
                .bind(c.quality_rating)
                .bind(c.onboarding_type)
                .bind(&c.clinic_id)
                .bind(now)
                .bind(hlc)
                .bind(dev)
                .bind(&id)
                .execute(&mut *tx.tx)
                .await?;
            id
        }
        None => {
            let id = clinicflow_domain::new_id();
            let q = tx.sql("INSERT INTO whatsapp_phone_numbers (id, whatsapp_business_account_id, phone_number_id, display_phone_number, verified_name, quality_rating, status, is_active, onboarding_type, bot_scope, clinic_id, connected_at, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, ?, 'connected', 1, ?, 'all', ?, ?, 1, ?, ?)");
            let (hlc, dev) = (tx.hlc(), tx.device());
            sqlx::query(&q)
                .bind(&id)
                .bind(&account_id)
                .bind(c.phone_number_id)
                .bind(c.display_phone_number)
                .bind(c.verified_name)
                .bind(c.quality_rating)
                .bind(c.onboarding_type)
                .bind(&c.clinic_id)
                .bind(now)
                .bind(hlc)
                .bind(dev)
                .execute(&mut *tx.tx)
                .await?;
            id
        }
    };
    tx.log(
        "whatsapp_phone_numbers",
        &number_id,
        "upsert",
        &json!({"phone_number_id": c.phone_number_id, "display": c.display_phone_number, "onboarding_type": c.onboarding_type}),
    )
    .await?;
    Ok(number_id)
}

/// Text fields on a number that the server sets (sync error, bot scope, status). Not in the change log.
#[derive(Clone, Copy, Debug)]
pub enum NumberField {
    SyncError,
    BotScope,
    Status,
}

impl NumberField {
    fn column(self) -> &'static str {
        match self {
            NumberField::SyncError => "sync_error",
            NumberField::BotScope => "bot_scope",
            NumberField::Status => "status",
        }
    }
}

pub async fn set_text(db: &Db, id: &str, field: NumberField, value: Option<&str>) -> Result<()> {
    let q =
        db.sql(&format!("UPDATE whatsapp_phone_numbers SET {} = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?", field.column()));
    sqlx::query(&q).bind(value).bind(db.hlc()).bind(db.device_id()).bind(id).execute(db.pool()).await?;
    Ok(())
}

/// Stamp one of the time columns on a number (`contacts_sync_requested_at`, `history_synced_at`…).
pub async fn stamp_number(db: &Db, id: &str, column: &str) -> Result<()> {
    const ALLOWED: [&str; 5] = ["contacts_sync_requested_at", "history_sync_requested_at", "contacts_synced_at", "history_synced_at", "last_app_echo_at"];
    if !ALLOWED.contains(&column) {
        return Err(StoreError::Invalid(format!("not a time column: {column}")));
    }
    sqlx::query(&db.sql(&format!("UPDATE whatsapp_phone_numbers SET {column} = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?")))
        .bind(now_ms())
        .bind(db.hlc())
        .bind(db.device_id())
        .bind(id)
        .execute(db.pool())
        .await?;
    Ok(())
}

pub async fn disconnect(db: &Db, id: &str) -> Result<()> {
    sqlx::query(&db.sql(
        "UPDATE whatsapp_phone_numbers SET is_active = 0, status = 'disconnected', version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?",
    ))
    .bind(db.hlc())
    .bind(db.device_id())
    .bind(id)
    .execute(db.pool())
    .await?;
    Ok(())
}

// ---------- webhook inbox ----------

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct InboxRow {
    pub id: String,
    pub kind: String,
    pub payload: String,
    pub attempts: i64,
}

/// Store a webhook item once. `false` when it was already stored (a retry from Meta).
pub async fn inbox_insert(db: &Db, external_id: &str, kind: &str, payload: &Value) -> Result<bool> {
    let r = sqlx::query(&db.sql("INSERT INTO webhook_inbox (id, provider, external_id, kind, payload, status, attempts, received_at) VALUES (?, 'whatsapp', ?, ?, ?, 'pending', 0, ?) ON CONFLICT (provider, external_id) DO NOTHING"))
        .bind(clinicflow_domain::new_id())
        .bind(external_id)
        .bind(kind)
        .bind(payload.to_string())
        .bind(now_ms())
        .execute(db.pool())
        .await?;
    Ok(r.rows_affected() == 1)
}

pub async fn inbox_claim(db: &Db, limit: i64) -> Result<Vec<InboxRow>> {
    let rows: Vec<InboxRow> = sqlx::query_as(&db.sql(
        "SELECT id, kind, payload, attempts FROM webhook_inbox WHERE provider = 'whatsapp' AND status IN ('pending', 'retry') ORDER BY received_at, id LIMIT ?",
    ))
    .bind(limit)
    .fetch_all(db.pool())
    .await?;
    let mut out = Vec::new();
    for r in rows {
        let u = sqlx::query(&db.sql("UPDATE webhook_inbox SET status = 'processing', attempts = attempts + 1 WHERE id = ? AND status IN ('pending', 'retry')"))
            .bind(&r.id)
            .execute(db.pool())
            .await?;
        if u.rows_affected() == 1 {
            out.push(r);
        }
    }
    Ok(out)
}

pub async fn inbox_done(db: &Db, id: &str) -> Result<()> {
    sqlx::query(&db.sql("UPDATE webhook_inbox SET status = 'done', processed_at = ?, last_error = NULL WHERE id = ?"))
        .bind(now_ms())
        .bind(id)
        .execute(db.pool())
        .await?;
    Ok(())
}

pub async fn inbox_fail(db: &Db, row: &InboxRow, err: &str) -> Result<()> {
    let status = if row.attempts + 1 >= 5 { "failed" } else { "retry" };
    let e: String = err.chars().take(500).collect();
    sqlx::query(&db.sql("UPDATE webhook_inbox SET status = ?, last_error = ? WHERE id = ?")).bind(status).bind(e).bind(&row.id).execute(db.pool()).await?;
    Ok(())
}

// ---------- conversations ----------

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Conversation {
    pub id: String,
    pub whatsapp_phone_number_id: String,
    pub wa_id: String,
    pub contact_name: Option<String>,
    pub patient_id: Option<String>,
    pub state: String,
    pub assigned_user_id: Option<String>,
    pub bot_paused_until: Option<i64>,
    pub last_message_at: Option<i64>,
    pub last_inbound_at: Option<i64>,
    pub last_message_preview: Option<String>,
    pub unread: i64,
}

const CONV: &str = "SELECT id, whatsapp_phone_number_id, wa_id, contact_name, patient_id, state, assigned_user_id, bot_paused_until, last_message_at, last_inbound_at, last_message_preview, unread FROM whatsapp_conversations";

/// One conversation per (number, sender); made on first contact with `state`.
pub async fn conversation(db: &Db, number_id: &str, wa_id: &str, state: &str) -> Result<Conversation> {
    let find = db.sql(&format!("{CONV} WHERE whatsapp_phone_number_id = ? AND wa_id = ?"));
    if let Some(c) = sqlx::query_as(&find).bind(number_id).bind(wa_id).fetch_optional(db.pool()).await? {
        return Ok(c);
    }
    let id = clinicflow_domain::new_id();
    let mut tx = db.begin().await?;
    let q = tx.sql("INSERT INTO whatsapp_conversations (id, whatsapp_phone_number_id, wa_id, state, unread, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, 0, 1, ?, ?) ON CONFLICT (whatsapp_phone_number_id, wa_id) DO NOTHING");
    let (hlc, dev) = (tx.hlc(), tx.device());
    let r = sqlx::query(&q).bind(&id).bind(number_id).bind(wa_id).bind(state).bind(hlc).bind(dev).execute(&mut *tx.tx).await?;
    if r.rows_affected() == 1 {
        tx.log("whatsapp_conversations", &id, "insert", &json!({"whatsapp_phone_number_id": number_id, "wa_id": wa_id, "state": state})).await?;
    }
    tx.commit().await?;
    sqlx::query_as(&find).bind(number_id).bind(wa_id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)
}

pub async fn conversation_by_id(db: &Db, id: &str) -> Result<Conversation> {
    sqlx::query_as(&db.sql(&format!("{CONV} WHERE id = ?"))).bind(id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)
}

pub async fn conversations(db: &Db, state: Option<&str>, limit: i64) -> Result<Vec<Conversation>> {
    let q = db.sql(&format!("{CONV} WHERE deleted_at IS NULL{} ORDER BY last_message_at DESC LIMIT ?", if state.is_some() { " AND state = ?" } else { "" }));
    let mut query = sqlx::query_as(&q);
    if let Some(s) = state {
        query = query.bind(s.to_owned());
    }
    Ok(query.bind(limit).fetch_all(db.pool()).await?)
}

/// Fields to change on a conversation after a message. `None` leaves a field as it is.
#[derive(Default)]
pub struct ConvUpdate {
    pub state: Option<String>,
    pub bot_paused_until: Option<Option<i64>>,
    pub last_message_at: Option<i64>,
    pub last_inbound_at: Option<i64>,
    pub preview: Option<String>,
    pub unread: Option<i64>,
    pub add_unread: bool,
    pub contact_name_if_empty: Option<String>,
}

pub async fn update_conversation(tx: &mut Tx, id: &str, u: &ConvUpdate) -> Result<()> {
    let mut sets = vec!["version = version + 1".to_owned(), "updated_at = ?".to_owned(), "updated_by_device = ?".to_owned()];
    let mut text: Vec<Option<String>> = Vec::new();
    let mut nums: Vec<Option<i64>> = Vec::new();
    let mut order: Vec<char> = Vec::new();
    if let Some(s) = &u.state {
        sets.push("state = ?".into());
        text.push(Some(s.clone()));
        order.push('t');
    }
    if let Some(p) = u.bot_paused_until {
        sets.push("bot_paused_until = ?".into());
        nums.push(p);
        order.push('n');
    }
    if let Some(t) = u.last_message_at {
        sets.push("last_message_at = CASE WHEN last_message_at IS NULL OR last_message_at < ? THEN ? ELSE last_message_at END".into());
        nums.push(Some(t));
        order.push('n');
        nums.push(Some(t));
        order.push('n');
    }
    if let Some(t) = u.last_inbound_at {
        sets.push("last_inbound_at = CASE WHEN last_inbound_at IS NULL OR last_inbound_at < ? THEN ? ELSE last_inbound_at END".into());
        nums.push(Some(t));
        order.push('n');
        nums.push(Some(t));
        order.push('n');
    }
    if let Some(p) = &u.preview {
        sets.push("last_message_preview = ?".into());
        text.push(Some(p.chars().take(150).collect()));
        order.push('t');
    }
    if let Some(n) = u.unread {
        sets.push("unread = ?".into());
        nums.push(Some(n));
        order.push('n');
    }
    if u.add_unread {
        sets.push("unread = unread + 1".into());
    }
    if let Some(n) = &u.contact_name_if_empty {
        sets.push("contact_name = COALESCE(contact_name, ?)".into());
        text.push(Some(n.chars().take(160).collect()));
        order.push('t');
    }
    let q = tx.sql(&format!("UPDATE whatsapp_conversations SET {} WHERE id = ?", sets.join(", ")));
    let (hlc, dev) = (tx.hlc(), tx.device());
    let mut query = sqlx::query(&q).bind(hlc).bind(dev);
    let (mut ti, mut ni) = (text.into_iter(), nums.into_iter());
    for k in order {
        query = if k == 't' { query.bind(ti.next().flatten()) } else { query.bind(ni.next().flatten()) };
    }
    query.bind(id).execute(&mut *tx.tx).await?;
    tx.log("whatsapp_conversations", id, "update", &json!({"state": u.state})).await?;
    Ok(())
}

pub async fn fill_contact_name(db: &Db, number_id: &str, wa_id: &str, name: &str) -> Result<u64> {
    let r =
        sqlx::query(&db.sql("UPDATE whatsapp_conversations SET contact_name = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE whatsapp_phone_number_id = ? AND wa_id = ? AND contact_name IS NULL"))
            .bind(name)
            .bind(db.hlc())
            .bind(db.device_id())
            .bind(number_id)
            .bind(wa_id)
            .execute(db.pool())
            .await?;
    Ok(r.rows_affected())
}

// ---------- messages ----------

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Message {
    pub id: String,
    pub whatsapp_conversation_id: String,
    pub direction: String,
    pub source: String,
    pub wamid: Option<String>,
    #[sqlx(rename = "type")]
    #[serde(rename = "type")]
    pub kind: String,
    pub body: Option<String>,
    pub status: String,
    pub error: Option<String>,
    pub sent_by_user_id: Option<String>,
    pub created_at: i64,
}

pub struct NewMessage<'a> {
    pub conversation_id: &'a str,
    pub direction: &'a str,
    pub source: &'a str,
    pub wamid: Option<&'a str>,
    pub kind: &'a str,
    pub body: Option<&'a str>,
    pub payload: &'a Value,
    pub status: &'a str,
    pub sent_by: Option<&'a str>,
    pub at: i64,
}

/// Store a message. `Ok(None)` when a message with this wamid is already stored.
pub async fn insert_message(tx: &mut Tx, m: &NewMessage<'_>) -> Result<Option<String>> {
    if let Some(w) = m.wamid {
        let seen: Option<String> = sqlx::query_scalar(&tx.sql("SELECT id FROM whatsapp_messages WHERE wamid = ?")).bind(w).fetch_optional(&mut *tx.tx).await?;
        if seen.is_some() {
            return Ok(None);
        }
    }
    let id = clinicflow_domain::new_id();
    let q = tx.sql("INSERT INTO whatsapp_messages (id, whatsapp_conversation_id, direction, source, wamid, type, body, payload, status, sent_by_user_id, created_at, status_at, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)");
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&q)
        .bind(&id)
        .bind(m.conversation_id)
        .bind(m.direction)
        .bind(m.source)
        .bind(m.wamid)
        .bind(m.kind)
        .bind(m.body)
        .bind(m.payload.to_string())
        .bind(m.status)
        .bind(m.sent_by)
        .bind(m.at)
        .bind(now_ms())
        .bind(hlc)
        .bind(dev)
        .execute(&mut *tx.tx)
        .await?;
    tx.log(
        "whatsapp_messages",
        &id,
        "insert",
        &json!({"whatsapp_conversation_id": m.conversation_id, "direction": m.direction, "source": m.source, "kind": m.kind}),
    )
    .await?;
    Ok(Some(id))
}

/// The buttons and list lines of the clinic's last messages in a chat, newest first: (message, payload).
pub async fn last_sent(db: &Db, conversation_id: &str, limit: i64) -> Result<Vec<(String, String)>> {
    let q = "SELECT id, payload FROM whatsapp_messages WHERE whatsapp_conversation_id = ? AND direction = 'out' ORDER BY created_at DESC LIMIT ?";
    Ok(sqlx::query_as(&db.sql(q)).bind(conversation_id).bind(limit).fetch_all(db.pool()).await?)
}

pub async fn messages(db: &Db, conversation_id: &str, limit: i64) -> Result<Vec<Message>> {
    let mut v: Vec<Message> = sqlx::query_as(&db.sql("SELECT id, whatsapp_conversation_id, direction, source, wamid, type, body, status, error, sent_by_user_id, created_at FROM whatsapp_messages WHERE whatsapp_conversation_id = ? ORDER BY created_at DESC LIMIT ?"))
        .bind(conversation_id)
        .bind(limit)
        .fetch_all(db.pool())
        .await?;
    v.reverse();
    Ok(v)
}

/// Delivery status from Meta. Only moves forward (sent → delivered → read); failed always wins.
pub async fn set_status(db: &Db, wamid: &str, status: &str, error: Option<&str>) -> Result<()> {
    let rank = |s: &str| match s {
        "queued" => 0,
        "sent" => 1,
        "delivered" => 2,
        "read" => 3,
        "failed" => 9,
        _ => -1,
    };
    let cur: Option<String> = sqlx::query_scalar(&db.sql("SELECT status FROM whatsapp_messages WHERE wamid = ?")).bind(wamid).fetch_optional(db.pool()).await?;
    let Some(cur) = cur else { return Ok(()) };
    if rank(status) <= rank(&cur) {
        return Ok(());
    }
    sqlx::query(&db.sql(
        "UPDATE whatsapp_messages SET status = ?, error = ?, status_at = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE wamid = ?",
    ))
    .bind(status)
    .bind(error)
    .bind(now_ms())
    .bind(db.hlc())
    .bind(db.device_id())
    .bind(wamid)
    .execute(db.pool())
    .await?;
    Ok(())
}

/// After the worker sends a queued message: its wamid and status.
pub async fn mark_sent(db: &Db, message_id: &str, wamid: Option<&str>, status: &str, error: Option<&str>) -> Result<()> {
    sqlx::query(&db.sql("UPDATE whatsapp_messages SET wamid = ?, status = ?, error = ?, status_at = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?"))
        .bind(wamid)
        .bind(status)
        .bind(error)
        .bind(now_ms())
        .bind(db.hlc())
        .bind(db.device_id())
        .bind(message_id)
        .execute(db.pool())
        .await?;
    Ok(())
}
