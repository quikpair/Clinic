//! Stock moved between the company's clinics (today's spec §90; mock-up stock-transfers.html, port step 7f).
//! requested → approved → sent → received, or cancelled before it is sent. Sending takes the units off the sender's
//! shelf (earliest expiry first); receiving puts what came on the other shelf. Each side only writes its own stock:
//! what is on the way, and any shortage, is on the transfer itself.

use super::lab::{V, insert, update};
use super::notifications::{self, New, To};
use super::stock::{counter_location, post};
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::roles::Role;
use clinicflow_domain::{new_id, numbering};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Who is asking: their clinic (None works for every clinic) and whether they may approve.
#[derive(Debug, Clone, Copy)]
pub struct Who<'a> {
    pub user_id: &'a str,
    pub clinic: Option<&'a str>,
    pub approver: bool,
}

impl Who<'_> {
    fn at(&self, clinic_id: &str) -> bool {
        self.clinic.is_none_or(|c| c == clinic_id)
    }
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Place {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Transfer {
    pub id: String,
    pub transfer_no: String,
    pub from_clinic_id: String,
    pub from_name: String,
    pub to_clinic_id: String,
    pub to_name: String,
    pub status: String,
    pub notes: Option<String>,
    pub requested_by_name: Option<String>,
    pub approved_by_name: Option<String>,
    pub sent_by_name: Option<String>,
    pub sent_at: Option<i64>,
    pub received_by_name: Option<String>,
    pub received_at: Option<i64>,
    pub short_reason: Option<String>,
    pub cancel_reason: Option<String>,
    pub created_at: i64,
    pub medicines: i64,
    /// Units sent that did not come.
    pub short: i64,
}

const TRANSFER: &str = "SELECT t.id, t.transfer_no, t.from_clinic_id, f.name AS from_name, t.to_clinic_id, c.name AS to_name, t.status, t.notes, \
     ru.name AS requested_by_name, au.name AS approved_by_name, su.name AS sent_by_name, t.sent_at, cu.name AS received_by_name, t.received_at, \
     t.short_reason, t.cancel_reason, t.created_at, \
     (SELECT CAST(COUNT(*) AS BIGINT) FROM stock_transfer_items i WHERE i.transfer_id = t.id AND i.deleted_at IS NULL) AS medicines, \
     CAST(COALESCE((SELECT SUM(b.sent - b.received) FROM stock_transfer_batches b WHERE b.transfer_id = t.id AND b.received IS NOT NULL AND b.deleted_at IS NULL), 0) AS BIGINT) AS short \
     FROM stock_transfers t JOIN clinics f ON f.id = t.from_clinic_id JOIN clinics c ON c.id = t.to_clinic_id \
     LEFT JOIN users ru ON ru.id = t.requested_by LEFT JOIN users au ON au.id = t.approved_by \
     LEFT JOIN users su ON su.id = t.sent_by LEFT JOIN users cu ON cu.id = t.received_by WHERE t.deleted_at IS NULL";

#[derive(Debug, Clone, Serialize)]
pub struct List {
    /// The user's own clinic; None works for all of them.
    pub own: Option<String>,
    pub clinics: Vec<Place>,
    /// Transfers waiting for something this person can do.
    pub to_do: i64,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Row {
    #[serde(flatten)]
    pub transfer: Transfer,
    pub can: Can,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Can {
    pub approve: bool,
    pub send: bool,
    pub receive: bool,
    pub cancel: bool,
}

fn can(status: &str, from: &str, to: &str, who: Who<'_>) -> Can {
    let open = matches!(status, "requested" | "approved");
    Can {
        approve: status == "requested" && who.approver && who.at(from),
        send: status == "approved" && who.at(from),
        receive: status == "sent" && who.at(to),
        cancel: open && (who.at(from) || who.at(to)),
    }
}

fn with_can(t: Transfer, who: Who<'_>) -> Row {
    let can = can(&t.status, &t.from_clinic_id, &t.to_clinic_id, who);
    Row { transfer: t, can }
}

/// The clinic's transfers in both directions: open ones first, then the latest 100 finished ones.
pub async fn list(db: &Db, who: Who<'_>) -> Result<List> {
    let clinics = sqlx::query_as(&db.sql("SELECT id, name FROM clinics WHERE deleted_at IS NULL ORDER BY name")).fetch_all(db.pool()).await?;
    let mut rows = Vec::new();
    for tail in [
        "AND t.status IN ('requested', 'approved', 'sent') ORDER BY t.created_at DESC, t.id DESC",
        "AND t.status IN ('received', 'cancelled') ORDER BY t.created_at DESC, t.id DESC LIMIT 100",
    ] {
        let mine = if who.clinic.is_some() { "AND (t.from_clinic_id = ? OR t.to_clinic_id = ?)" } else { "" };
        let sql = db.sql(&format!("{TRANSFER} {mine} {tail}"));
        let mut q = sqlx::query_as::<_, Transfer>(&sql);
        if let Some(c) = who.clinic {
            q = q.bind(c).bind(c);
        }
        rows.extend(q.fetch_all(db.pool()).await?.into_iter().map(|t| with_can(t, who)));
    }
    let to_do = rows.iter().filter(|r| r.can.approve || r.can.send || r.can.receive).count() as i64;
    Ok(List { own: who.clinic.map(String::from), clinics, to_do, rows })
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Item {
    pub id: String,
    pub medicine_id: String,
    pub name: String,
    pub form: String,
    pub pack_size: i64,
    pub quantity: i64,
    /// On the sending clinic's shelf now.
    pub on_shelf: i64,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Batch {
    pub id: String,
    pub medicine_id: String,
    pub name: String,
    pub batch_no: String,
    pub expiry_date: String,
    pub sent: i64,
    pub received: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Detail {
    #[serde(flatten)]
    pub row: Row,
    pub items: Vec<Item>,
    pub batches: Vec<Batch>,
}

/// Units a clinic can use of medicine `m`: binds the clinic, then today.
const ON_SHELF: &str = "CAST(COALESCE((SELECT SUM(s.qty_available) FROM stock s JOIN stock_batches b ON b.id = s.batch_id \
     JOIN inventory_locations l ON l.id = s.location_id JOIN warehouses w ON w.id = l.warehouse_id \
     WHERE s.medicine_id = m.id AND w.clinic_id = ? AND l.is_sellable = 1 AND s.deleted_at IS NULL AND b.status = 'active' AND b.expiry_date > ?), 0) AS BIGINT)";

pub async fn detail(db: &Db, id: &str, who: Who<'_>) -> Result<Detail> {
    let t: Transfer = sqlx::query_as(&db.sql(&format!("{TRANSFER} AND t.id = ?"))).bind(id).fetch_optional(db.pool()).await?.ok_or(StoreError::NotFound)?;
    if !who.at(&t.from_clinic_id) && !who.at(&t.to_clinic_id) {
        return Err(StoreError::NotFound);
    }
    let items = sqlx::query_as(&db.sql(&format!(
        "SELECT i.id, i.medicine_id, m.name, m.form, m.pack_size, i.quantity, {ON_SHELF} AS on_shelf FROM stock_transfer_items i \
         JOIN medicines m ON m.id = i.medicine_id WHERE i.transfer_id = ? AND i.deleted_at IS NULL ORDER BY m.name"
    )))
    .bind(&t.from_clinic_id)
    .bind(today())
    .bind(id)
    .fetch_all(db.pool())
    .await?;
    let batches = sqlx::query_as(&db.sql(
        "SELECT x.id, x.medicine_id, m.name, b.batch_no, b.expiry_date, x.sent, x.received FROM stock_transfer_batches x \
         JOIN medicines m ON m.id = x.medicine_id JOIN stock_batches b ON b.id = x.batch_id \
         WHERE x.transfer_id = ? AND x.deleted_at IS NULL ORDER BY m.name, b.expiry_date, x.id",
    ))
    .bind(id)
    .fetch_all(db.pool())
    .await?;
    Ok(Detail { row: with_can(t, who), items, batches })
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Found {
    pub id: String,
    pub name: String,
    pub form: String,
    pub pack_size: i64,
    pub from_has: i64,
    pub to_has: i64,
}

/// Medicines to pick for a transfer, with what each of the two clinics has.
pub async fn find(db: &Db, from: &str, to: &str, q: &str) -> Result<Vec<Found>> {
    let like = format!("%{}%", q.trim().to_lowercase());
    let day = today();
    Ok(sqlx::query_as(&db.sql(&format!(
        "SELECT m.id, m.name, m.form, m.pack_size, {ON_SHELF} AS from_has, {ON_SHELF} AS to_has FROM medicines m \
         WHERE m.is_active = 1 AND m.deleted_at IS NULL AND (LOWER(m.name) LIKE ? OR LOWER(COALESCE(m.generic_name, '')) LIKE ? OR LOWER(m.code) LIKE ?) \
         ORDER BY m.name LIMIT 12"
    )))
    .bind(from)
    .bind(&day)
    .bind(to)
    .bind(&day)
    .bind(&like)
    .bind(&like)
    .bind(&like)
    .fetch_all(db.pool())
    .await?)
}

// ---------------------------------------------------------------- the steps

#[derive(Debug, Clone, Deserialize)]
pub struct Line {
    pub medicine_id: String,
    /// Units (a tablet), not packs.
    pub quantity: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TransferIn {
    pub from_clinic_id: String,
    pub to_clinic_id: String,
    pub lines: Vec<Line>,
    #[serde(default)]
    pub notes: Option<String>,
}

/// Ask another clinic for stock, or offer it some. When the sending clinic's own approver writes it, it is approved.
pub async fn create(tx: &mut Tx, t: &TransferIn, who: Who<'_>) -> Result<String> {
    if t.from_clinic_id == t.to_clinic_id {
        return Err(StoreError::Invalid("Pick two different clinics".into()));
    }
    if !who.at(&t.from_clinic_id) && !who.at(&t.to_clinic_id) {
        return Err(StoreError::Invalid("One of the two must be your own clinic".into()));
    }
    let known: i64 = sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM clinics WHERE id IN (?, ?) AND deleted_at IS NULL"))
        .bind(&t.from_clinic_id)
        .bind(&t.to_clinic_id)
        .fetch_one(&mut *tx.tx)
        .await?;
    if known != 2 {
        return Err(StoreError::Invalid("Pick the clinics".into()));
    }
    if t.lines.is_empty() {
        return Err(StoreError::Invalid("Add the medicines to move".into()));
    }
    let mut seen = BTreeSet::new();
    for l in &t.lines {
        let name: String = sqlx::query_scalar(&tx.sql("SELECT name FROM medicines WHERE id = ? AND deleted_at IS NULL"))
            .bind(&l.medicine_id)
            .fetch_optional(&mut *tx.tx)
            .await?
            .ok_or_else(|| StoreError::Invalid("A medicine on the transfer is not in the list".into()))?;
        if l.quantity < 1 {
            return Err(StoreError::Invalid(format!("{name}: give how many")));
        }
        if !seen.insert(&l.medicine_id) {
            return Err(StoreError::Invalid(format!("{name} is on the transfer twice")));
        }
    }
    let approved = who.approver && who.at(&t.from_clinic_id);
    let id = new_id();
    let now = now_ms();
    let no = tx.issue_number(numbering::STOCK_TRANSFER, &t.from_clinic_id).await?;
    insert(
        tx,
        "stock_transfers",
        &id,
        &[
            ("transfer_no", V::T(Some(&no))),
            ("from_clinic_id", V::T(Some(&t.from_clinic_id))),
            ("to_clinic_id", V::T(Some(&t.to_clinic_id))),
            ("status", V::T(Some(if approved { "approved" } else { "requested" }))),
            ("notes", V::T(t.notes.as_deref().map(str::trim).filter(|n| !n.is_empty()))),
            ("requested_by", V::T(Some(who.user_id))),
            ("approved_by", V::T(approved.then_some(who.user_id))),
            ("approved_at", V::N(approved.then_some(now))),
            ("created_at", V::N(Some(now))),
        ],
    )
    .await?;
    for l in &t.lines {
        let cols = [("transfer_id", V::T(Some(&id))), ("medicine_id", V::T(Some(&l.medicine_id))), ("quantity", V::N(Some(l.quantity)))];
        insert(tx, "stock_transfer_items", &new_id(), &cols).await?;
    }
    if !approved {
        let what = format!("{no}: {} medicine{}", t.lines.len(), if t.lines.len() == 1 { "" } else { "s" });
        tell(tx, &[Role::PharmacyManager, Role::InventoryManager, Role::WarehouseManager], &t.from_clinic_id, who, "Stock transfer to approve", what).await?;
    }
    Ok(id)
}

/// Tell everyone holding one of these roles at this clinic (or at every clinic), each once, except who did it.
async fn tell(tx: &mut Tx, roles: &[Role], clinic_id: &str, who: Who<'_>, title: &str, body: String) -> Result<()> {
    let mut users = BTreeSet::new();
    for r in roles {
        let at: Vec<String> = sqlx::query_scalar(&tx.sql(
            "SELECT DISTINCT u.id FROM users u JOIN user_roles ur ON ur.user_id = u.id JOIN roles r ON r.id = ur.role_id \
             WHERE r.key = ? AND (ur.clinic_id = ? OR ur.clinic_id IS NULL) AND u.status = 'active' AND u.deleted_at IS NULL AND ur.deleted_at IS NULL",
        ))
        .bind(r.as_str())
        .bind(clinic_id)
        .fetch_all(&mut *tx.tx)
        .await?;
        users.extend(at);
    }
    for u in users.iter().filter(|u| *u != who.user_id) {
        notifications::notify(
            tx,
            New {
                to: To::User(u),
                clinic_id: Some(clinic_id),
                kind: "pharmacy.transfer",
                title: title.into(),
                body: body.clone(),
                action_url: Some("/stock".into()),
                urgent: false,
            },
        )
        .await?;
    }
    Ok(())
}

struct Head {
    no: String,
    from: String,
    to: String,
    status: String,
}

async fn head(tx: &mut Tx, id: &str, who: Who<'_>) -> Result<(Head, Can)> {
    let (no, from, to, status): (String, String, String, String) =
        sqlx::query_as(&tx.sql("SELECT transfer_no, from_clinic_id, to_clinic_id, status FROM stock_transfers WHERE id = ? AND deleted_at IS NULL"))
            .bind(id)
            .fetch_optional(&mut *tx.tx)
            .await?
            .ok_or(StoreError::NotFound)?;
    if !who.at(&from) && !who.at(&to) {
        return Err(StoreError::NotFound);
    }
    let c = can(&status, &from, &to, who);
    Ok((Head { no, from, to, status }, c))
}

/// Move the status on, only if nobody else did meanwhile: two people pressing Send or Receive move the stock once.
async fn step(tx: &mut Tx, id: &str, from: &str, to: &str) -> Result<()> {
    let done = sqlx::query(&tx.sql("UPDATE stock_transfers SET status = ? WHERE id = ? AND status = ?"))
        .bind(to)
        .bind(id)
        .bind(from)
        .execute(&mut *tx.tx)
        .await?
        .rows_affected();
    if done == 1 { Ok(()) } else { Err(StoreError::Conflict("Someone else just changed this transfer".into())) }
}

fn refused(h: &Head, what: &str) -> StoreError {
    StoreError::Conflict(match h.status.as_str() {
        "requested" if what == "send" => "This transfer is not approved yet".into(),
        "sent" if what != "receive" => "The stock was already sent".into(),
        "received" => "The stock was already received".into(),
        "cancelled" => "This transfer was cancelled".into(),
        _ => match what {
            "approve" => "The sending clinic's pharmacy manager approves this".into(),
            "send" => "The sending clinic sends this".into(),
            "receive" if h.status == "sent" => "The clinic it was sent to receives this".into(),
            _ => "This cannot be done now".into(),
        },
    })
}

pub async fn approve(tx: &mut Tx, id: &str, who: Who<'_>) -> Result<()> {
    let (h, can) = head(tx, id, who).await?;
    if !can.approve {
        return Err(refused(&h, "approve"));
    }
    step(tx, id, "requested", "approved").await?;
    update(tx, "stock_transfers", id, &[("status", V::T(Some("approved"))), ("approved_by", V::T(Some(who.user_id))), ("approved_at", V::N(Some(now_ms())))])
        .await
}

/// Send it: the units leave the sender's shelf, earliest expiry first. `sending`: item id → units, up to what was
/// asked (missing = all asked, 0 = leave this medicine out).
pub async fn send(tx: &mut Tx, id: &str, sending: &BTreeMap<String, i64>, who: Who<'_>) -> Result<()> {
    let (h, can) = head(tx, id, who).await?;
    if !can.send {
        return Err(refused(&h, "send"));
    }
    step(tx, id, "approved", "sent").await?;
    let loc = counter_location(tx, &h.from).await?;
    let items: Vec<(String, String, String, i64)> = sqlx::query_as(&tx.sql(
        "SELECT i.id, i.medicine_id, m.name, i.quantity FROM stock_transfer_items i JOIN medicines m ON m.id = i.medicine_id \
         WHERE i.transfer_id = ? AND i.deleted_at IS NULL ORDER BY m.name",
    ))
    .bind(id)
    .fetch_all(&mut *tx.tx)
    .await?;
    let mut total = 0;
    for (item, medicine_id, name, asked) in items {
        let mut left = sending.get(&item).copied().unwrap_or(asked);
        if left < 0 || left > asked {
            return Err(StoreError::Invalid(format!("{name}: send up to {asked}")));
        }
        total += left;
        let batches: Vec<(String, i64)> = sqlx::query_as(&tx.sql(
            "SELECT s.batch_id, s.qty_available FROM stock s JOIN stock_batches b ON b.id = s.batch_id \
             WHERE s.location_id = ? AND s.medicine_id = ? AND s.qty_available > 0 AND s.deleted_at IS NULL AND b.status = 'active' AND b.expiry_date > ? \
             ORDER BY b.expiry_date, b.id",
        ))
        .bind(&loc)
        .bind(&medicine_id)
        .bind(today())
        .fetch_all(&mut *tx.tx)
        .await?;
        let have: i64 = batches.iter().map(|b| b.1).sum();
        if left > have {
            return Err(StoreError::Conflict(format!("{name}: only {have} on the shelf")));
        }
        for (batch, qty) in batches {
            let take = left.min(qty);
            if take == 0 {
                break;
            }
            left -= take;
            post(tx, &loc, &batch, &medicine_id, &[("available", -take)], "transfer_out", (Some("stock_transfer"), Some(id)), Some(&h.no), who.user_id).await?;
            insert(
                tx,
                "stock_transfer_batches",
                &new_id(),
                &[
                    ("transfer_id", V::T(Some(id))),
                    ("medicine_id", V::T(Some(&medicine_id))),
                    ("batch_id", V::T(Some(&batch))),
                    ("sent", V::N(Some(take))),
                    ("received", V::N(None)),
                ],
            )
            .await?;
        }
    }
    if total == 0 {
        return Err(StoreError::Invalid("Say how many are sent, or cancel the transfer".into()));
    }
    update(tx, "stock_transfers", id, &[("status", V::T(Some("sent"))), ("sent_by", V::T(Some(who.user_id))), ("sent_at", V::N(Some(now_ms())))]).await?;
    tell(tx, &[Role::Pharmacist, Role::PharmacyManager], &h.to, who, "Stock is on the way", format!("{}: check it when it comes", h.no)).await
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Receive {
    /// Sent batch row → units that came (missing = all sent).
    #[serde(default)]
    pub received: BTreeMap<String, i64>,
    /// Needed when fewer came than were sent.
    #[serde(default)]
    pub short_reason: Option<String>,
}

/// It came: what came goes on this clinic's shelf. Units that did not come stay on the transfer as short.
pub async fn receive(tx: &mut Tx, id: &str, r: &Receive, who: Who<'_>) -> Result<()> {
    let (h, can) = head(tx, id, who).await?;
    if !can.receive {
        return Err(refused(&h, "receive"));
    }
    step(tx, id, "sent", "received").await?;
    let loc = counter_location(tx, &h.to).await?;
    let sent: Vec<(String, String, String, String, i64)> = sqlx::query_as(&tx.sql(
        "SELECT x.id, x.medicine_id, x.batch_id, m.name, x.sent FROM stock_transfer_batches x JOIN medicines m ON m.id = x.medicine_id \
         WHERE x.transfer_id = ? AND x.deleted_at IS NULL ORDER BY x.id",
    ))
    .bind(id)
    .fetch_all(&mut *tx.tx)
    .await?;
    if sent.is_empty() {
        return Err(StoreError::Conflict("The list of what was sent has not reached this clinic yet".into()));
    }
    let mut short = 0;
    for (row, medicine_id, batch_id, name, sent) in sent {
        let got = r.received.get(&row).copied().unwrap_or(sent);
        if got < 0 || got > sent {
            return Err(StoreError::Invalid(format!("{name}: {sent} were sent")));
        }
        short += sent - got;
        post(tx, &loc, &batch_id, &medicine_id, &[("available", got)], "transfer_in", (Some("stock_transfer"), Some(id)), Some(&h.no), who.user_id).await?;
        update(tx, "stock_transfer_batches", &row, &[("received", V::N(Some(got)))]).await?;
    }
    let reason = r.short_reason.as_deref().map(str::trim).filter(|x| !x.is_empty());
    if short > 0 && reason.is_none() {
        return Err(StoreError::Invalid(format!("{short} are missing: say what happened")));
    }
    update(
        tx,
        "stock_transfers",
        id,
        &[
            ("status", V::T(Some("received"))),
            ("received_by", V::T(Some(who.user_id))),
            ("received_at", V::N(Some(now_ms()))),
            ("short_reason", V::T(reason.filter(|_| short > 0))),
        ],
    )
    .await?;
    if short > 0 {
        tell(tx, &[Role::PharmacyManager], &h.from, who, "Stock came short", format!("{}: {short} did not come", h.no)).await?;
    }
    Ok(())
}

/// Either clinic can call it off until the stock is sent.
pub async fn cancel(tx: &mut Tx, id: &str, reason: &str, who: Who<'_>) -> Result<()> {
    let (h, can) = head(tx, id, who).await?;
    if !can.cancel {
        return Err(refused(&h, "cancel"));
    }
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Say why the transfer is cancelled".into()));
    }
    step(tx, id, &h.status, "cancelled").await?;
    update(tx, "stock_transfers", id, &[("status", V::T(Some("cancelled"))), ("cancel_reason", V::T(Some(reason)))]).await
}
