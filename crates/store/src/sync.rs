//! Sync between a clinic PC and the cloud (doc 03, D-4, D-10).
//!
//! Rows are copied whole. Each synced table already carries `updated_at` (HLC) and `updated_by_device`; the newer
//! change wins, ties go to the larger device id, so both sides end with the same row whatever order changes arrive
//! in. `synced_at` records when a row arrived here from elsewhere, so the cloud passes a late-arriving change on to
//! the other PCs. A row a unique index refuses (the same queue made in two places) is kept in `sync_issues` for a
//! person to look at; nothing is dropped silently.
//!
//! Stock counts are the exception: `stock` is not copied. Each movement that arrives is added to the count here, so
//! a sale at the counter and one online during an outage both come off, whichever was later ([`add_movement`]).
//!
//! The cloud side keeps `sync_nodes` (the PCs connected to the company); the PC keeps `sync_state` (where the cloud
//! is, its PC code and token, how far push and pull have got). Neither table is synced.

use crate::repo::auth::token_hash;
use crate::{Backend, Db, Result, StoreError, Tx, now_ms};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Tables that stay on each database. `stock` is worked out here from the movements that are copied.
const LOCAL_ONLY: &[&str] = &[
    "stock",
    "change_log",
    "outbox",
    "webhook_inbox",
    "number_sequences",
    "sessions",
    "two_step",
    "sign_in_tickets",
    "sign_in_failures",
    "schema_migrations",
    "sync_nodes",
    "sync_state",
    "sync_issues",
];

/// MRNs the cloud reserves for a PC at a time, and when the PC asks for more.
pub const MRN_BLOCK: i64 = 200;
pub const MRN_LOW: i64 = 50;

/// Rows per table in one push or pull.
pub const PAGE: i64 = 500;

/// Each round starts this far back (2 minutes of HLC), so a change whose transaction committed after a later one is
/// still picked up. Rows already here are skipped, so reading them twice is harmless.
pub const OVERLAP: i64 = 120_000 << 16;

/// Both sides must have the same tables: the number of tenant migrations.
pub fn schema_version() -> i64 {
    crate::migrate::TENANT.len() as i64
}

/// A synced table: its columns (true = BIGINT, false = TEXT) and primary key.
#[derive(Clone, Debug)]
pub struct Table {
    pub name: String,
    pub cols: Vec<(String, bool)>,
    pub pk: Vec<String>,
}

impl Table {
    fn int(&self, col: &str) -> Option<bool> {
        self.cols.iter().find(|(c, _)| c == col).map(|(_, i)| *i)
    }
}

/// Every synced table of this database (those with `updated_by_device`), by name.
pub async fn tables(db: &Db) -> Result<BTreeMap<String, Table>> {
    let cols: Vec<(String, String, String, i64)> = match db.backend() {
        Backend::Postgres => {
            sqlx::query_as(
                "SELECT c.table_name::text, c.column_name::text, c.data_type::text, \
                 COALESCE((SELECT k.ordinal_position::bigint FROM information_schema.table_constraints t \
                   JOIN information_schema.key_column_usage k ON k.constraint_name = t.constraint_name AND k.table_schema = t.table_schema AND k.table_name = t.table_name \
                   WHERE t.constraint_type = 'PRIMARY KEY' AND t.table_schema = c.table_schema AND t.table_name = c.table_name AND k.column_name = c.column_name), 0) \
                 FROM information_schema.columns c JOIN information_schema.tables tb ON tb.table_schema = c.table_schema AND tb.table_name = c.table_name \
                 WHERE c.table_schema = current_schema() AND tb.table_type = 'BASE TABLE' ORDER BY c.table_name, c.ordinal_position",
            )
            .fetch_all(db.pool())
            .await?
        }
        Backend::Sqlite => {
            sqlx::query_as(
                "SELECT m.name, p.name, p.type, CAST(p.pk AS INTEGER) FROM sqlite_master m, pragma_table_info(m.name) p \
                 WHERE m.type = 'table' AND m.name NOT LIKE 'sqlite_%' ORDER BY m.name, p.cid",
            )
            .fetch_all(db.pool())
            .await?
        }
    };
    let mut all: BTreeMap<String, (Table, Vec<(i64, String)>)> = BTreeMap::new();
    for (table, col, ty, pk) in cols {
        let e = all.entry(table.clone()).or_insert_with(|| (Table { name: table, cols: vec![], pk: vec![] }, vec![]));
        let int = matches!(ty.to_ascii_lowercase().as_str(), "bigint" | "integer" | "smallint" | "int");
        e.0.cols.push((col.clone(), int));
        if pk > 0 {
            e.1.push((pk, col));
        }
    }
    Ok(all
        .into_iter()
        .filter(|(name, (t, _))| !LOCAL_ONLY.contains(&name.as_str()) && t.int("updated_by_device").is_some() && t.int("synced_at").is_some())
        .map(|(name, (mut t, mut pk))| {
            pk.sort();
            t.pk = pk.into_iter().map(|(_, c)| c).collect();
            (name, t)
        })
        .collect())
}

/// When a row last changed here: its own change, or its arrival from elsewhere.
const STAMP: &str = "CASE WHEN synced_at IS NOT NULL AND synced_at > updated_at THEN synced_at ELSE updated_at END";

/// Which rows to hand out.
pub enum Rows<'a> {
    /// Changed by this device (a PC pushing its own work).
    MadeBy(&'a str),
    /// Changed anywhere except by this device (the cloud answering a PC's pull).
    NotMadeBy(&'a str),
}

/// Up to `limit` rows of a table changed after `since`, oldest first, with the stamp of the last one.
pub async fn changed(db: &Db, t: &Table, since: i64, rows: Rows<'_>, limit: i64) -> Result<(Vec<Map<String, Value>>, Option<i64>)> {
    let names = t.cols.iter().map(|(c, _)| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
    let (cmp, device) = match rows {
        Rows::MadeBy(d) => ("=", d),
        Rows::NotMadeBy(d) => ("<>", d),
    };
    let q = db
        .sql(&format!("SELECT {names}, {STAMP} AS sync_stamp FROM \"{}\" WHERE {STAMP} > ? AND updated_by_device {cmp} ? ORDER BY sync_stamp LIMIT ?", t.name));
    let found = sqlx::query(&q).bind(since).bind(device).bind(limit).fetch_all(db.pool()).await?;
    let mut out = Vec::with_capacity(found.len());
    let mut last = None;
    for r in &found {
        use sqlx::Row;
        let mut m = Map::new();
        for (i, (c, int)) in t.cols.iter().enumerate() {
            let v = if *int {
                r.try_get::<Option<i64>, _>(i)?.map(Value::from).unwrap_or(Value::Null)
            } else {
                r.try_get::<Option<String>, _>(i)?.map(Value::from).unwrap_or(Value::Null)
            };
            m.insert(c.clone(), v);
        }
        last = Some(r.try_get::<i64, _>(t.cols.len())?);
        out.push(m);
    }
    Ok((out, last))
}

/// What happened to a batch of incoming rows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Applied {
    pub applied: i64,
    /// Already here, or older than what is here.
    pub skipped: i64,
    /// Refused by a unique index; kept in `sync_issues`.
    pub issues: i64,
}

impl Applied {
    pub fn add(&mut self, o: &Applied) {
        self.applied += o.applied;
        self.skipped += o.skipped;
        self.issues += o.issues;
    }
}

/// A JSON value as the column's type.
enum Val {
    Int(Option<i64>),
    Text(Option<String>),
}

fn val(int: bool, v: Option<&Value>) -> Val {
    let v = v.unwrap_or(&Value::Null);
    if int {
        Val::Int(match v {
            Value::Number(n) => n.as_i64(),
            Value::Bool(b) => Some(*b as i64),
            Value::String(s) => s.parse().ok(),
            _ => None,
        })
    } else {
        Val::Text(match v {
            Value::Null => None,
            Value::String(s) => Some(s.clone()),
            other => Some(other.to_string()),
        })
    }
}

macro_rules! bind {
    ($q:expr, $v:expr) => {
        match $v {
            Val::Int(i) => $q.bind(i),
            Val::Text(s) => $q.bind(s),
        }
    };
}

/// Apply rows from another device in this transaction: insert what is new, replace what is older, skip the rest.
pub async fn apply(tx: &mut Tx, t: &Table, rows: &[Map<String, Value>]) -> Result<Applied> {
    let mut out = Applied::default();
    let where_pk = t.pk.iter().map(|c| format!("\"{c}\" = ?")).collect::<Vec<_>>().join(" AND ");
    let names = t.cols.iter().map(|(c, _)| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
    let marks = t.cols.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
    let sets = t.cols.iter().filter(|(c, _)| !t.pk.contains(c)).map(|(c, _)| format!("\"{c}\" = ?")).collect::<Vec<_>>().join(", ");
    let find = tx.sql(&format!("SELECT updated_at, updated_by_device FROM \"{}\" WHERE {where_pk}", t.name));
    let insert = tx.sql(&format!("INSERT INTO \"{}\" ({names}) VALUES ({marks})", t.name));
    let update = tx.sql(&format!("UPDATE \"{}\" SET {sets} WHERE {where_pk}", t.name));
    for row in rows {
        if t.pk.iter().any(|c| row.get(c).is_none_or(Value::is_null)) {
            return Err(StoreError::Invalid(format!("a {} row came without its key", t.name)));
        }
        let at = row.get("updated_at").and_then(Value::as_i64).ok_or_else(|| StoreError::Invalid(format!("a {} row came without updated_at", t.name)))?;
        let by = row.get("updated_by_device").and_then(Value::as_str).unwrap_or_default().to_owned();
        tx.db().observe(at);
        let mut q = sqlx::query_as::<_, (i64, String)>(&find);
        for c in &t.pk {
            q = bind!(q, val(t.int(c) == Some(true), row.get(c)));
        }
        let here = q.fetch_optional(&mut *tx.tx).await?;
        if let Some((h_at, h_by)) = &here
            && (at, by.as_str()) <= (*h_at, h_by.as_str())
        {
            out.skipped += 1;
            continue;
        }
        tx.touch(&t.name);
        let mut row = row.clone();
        row.insert("synced_at".into(), Value::from(tx.hlc()));
        let mut q = if here.is_some() { sqlx::query(&update) } else { sqlx::query(&insert) };
        if here.is_some() {
            for (c, int) in t.cols.iter().filter(|(c, _)| !t.pk.contains(c)) {
                q = bind!(q, val(*int, row.get(c)));
            }
            for c in &t.pk {
                q = bind!(q, val(t.int(c) == Some(true), row.get(c)));
            }
        } else {
            for (c, int) in &t.cols {
                q = bind!(q, val(*int, row.get(c)));
            }
        }
        sqlx::query("SAVEPOINT sync_row").execute(&mut *tx.tx).await?;
        match q.execute(&mut *tx.tx).await {
            Ok(_) => {
                sqlx::query("RELEASE SAVEPOINT sync_row").execute(&mut *tx.tx).await?;
                out.applied += 1;
                if t.name == "app_notifications" && here.is_none() {
                    let text = |c: &str| row.get(c).and_then(Value::as_str).unwrap_or_default();
                    let at = row.get("created_at").and_then(Value::as_i64).unwrap_or(0);
                    crate::repo::staff_push::later(tx, text("id"), text("user_id"), text("type"), text("priority") == "high", at).await?;
                }
                if t.name == "stock_movements" && here.is_none() && add_movement(tx, &row).await? {
                    out.issues += 1;
                }
            }
            Err(e) => {
                let unique = matches!(&e, sqlx::Error::Database(d) if d.is_unique_violation());
                sqlx::query("ROLLBACK TO SAVEPOINT sync_row").execute(&mut *tx.tx).await?;
                sqlx::query("RELEASE SAVEPOINT sync_row").execute(&mut *tx.tx).await?;
                if !unique {
                    return Err(e.into());
                }
                let key =
                    t.pk.iter()
                        .map(|c| row.get(c).map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).unwrap_or_default())
                        .collect::<Vec<_>>()
                        .join(":");
                let problem = format!("{} {key} clashes with a row already here (same number, code or day's queue)", t.name);
                sqlx::query(&tx.sql("INSERT INTO sync_issues (id, table_name, row_key, problem, row_data, origin_device, at) VALUES (?, ?, ?, ?, ?, ?, ?)"))
                    .bind(clinicflow_domain::new_id())
                    .bind(&t.name)
                    .bind(&key)
                    .bind(problem)
                    .bind(Value::Object(row.clone()).to_string())
                    .bind(&by)
                    .bind(now_ms())
                    .execute(&mut *tx.tx)
                    .await?;
                out.issues += 1;
            }
        }
    }
    Ok(out)
}

/// Add a stock movement that arrived from elsewhere to the count here. True when both sides sold the same units and
/// the count went below zero: that is kept as an issue, because only counting the shelf can tell.
async fn add_movement(tx: &mut Tx, row: &Map<String, Value>) -> Result<bool> {
    let text = |c: &str| row.get(c).and_then(Value::as_str).unwrap_or_default().to_owned();
    let (location, batch, medicine, bucket) = (text("location_id"), text("batch_id"), text("medicine_id"), text("bucket"));
    let qty = row.get("quantity").and_then(Value::as_i64).unwrap_or(0);
    if !["available", "reserved", "damaged", "quarantine", "in_transit"].contains(&bucket.as_str()) {
        return Err(StoreError::Invalid(format!("Unknown stock state {bucket}")));
    }
    let make = tx.sql(
        "INSERT INTO stock (id, location_id, batch_id, medicine_id, qty_available, qty_reserved, qty_damaged, qty_quarantine, qty_in_transit, version, updated_at, updated_by_device) \
         VALUES (?, ?, ?, ?, 0, 0, 0, 0, 0, 1, ?, ?) ON CONFLICT (location_id, batch_id) DO NOTHING",
    );
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&make).bind(clinicflow_domain::new_id()).bind(&location).bind(&batch).bind(&medicine).bind(hlc).bind(dev).execute(&mut *tx.tx).await?;
    let add = tx.sql(&format!(
        "UPDATE stock SET qty_{bucket} = qty_{bucket} + ?, version = version + 1, updated_at = ?, updated_by_device = ? \
         WHERE location_id = ? AND batch_id = ? RETURNING qty_{bucket}"
    ));
    let (hlc, dev) = (tx.hlc(), tx.device());
    let left: i64 = sqlx::query_scalar(&add).bind(qty).bind(hlc).bind(dev).bind(&location).bind(&batch).fetch_one(&mut *tx.tx).await?;
    // Below zero only just now: one issue, not one for each later movement. A batch's movements can also arrive out of
    // order, so [`settle_stock`] clears it when the rest brings the count back.
    if left >= 0 || left - qty < 0 {
        return Ok(false);
    }
    let what: Option<(String, String)> =
        sqlx::query_as(&tx.sql("SELECT m.name, b.batch_no FROM stock_batches b JOIN medicines m ON m.id = b.medicine_id WHERE b.id = ?"))
            .bind(&batch)
            .fetch_optional(&mut *tx.tx)
            .await?;
    let what = what.map(|(m, b)| format!("{m}, batch {b}")).unwrap_or_else(|| "A medicine".into());
    sqlx::query(&tx.sql("INSERT INTO sync_issues (id, table_name, row_key, problem, row_data, origin_device, at) VALUES (?, 'stock', ?, ?, ?, ?, ?)"))
        .bind(clinicflow_domain::new_id())
        .bind(format!("{location}:{batch}"))
        .bind(format!("{what}: more was sold in two places than there was. Count the shelf and correct it in Stock"))
        .bind(Value::Object(row.clone()).to_string())
        .bind(text("updated_by_device"))
        .bind(now_ms())
        .execute(&mut *tx.tx)
        .await?;
    Ok(true)
}

/// Close the below-zero issues whose count is right again, after movements that arrived later or a correction.
async fn settle_stock(db: &Db) -> Result<()> {
    let open: Vec<(String, String)> =
        sqlx::query_as("SELECT id, row_key FROM sync_issues WHERE table_name = 'stock' AND resolved_at IS NULL").fetch_all(db.pool()).await?;
    for (id, key) in open {
        let (location, batch) = key.split_once(':').unwrap_or((&key, ""));
        let below: i64 = sqlx::query_scalar(&db.sql(
            "SELECT CAST(COUNT(*) AS BIGINT) FROM stock WHERE location_id = ? AND batch_id = ? \
             AND (qty_available < 0 OR qty_reserved < 0 OR qty_damaged < 0 OR qty_quarantine < 0)",
        ))
        .bind(location)
        .bind(batch)
        .fetch_one(db.pool())
        .await?;
        if below == 0 {
            resolve_issue(db, &id).await?;
        }
    }
    Ok(())
}

// ---------- this PC's sync settings (`sync_state`) ----------

pub async fn state(db: &Db, key: &str) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(&db.sql("SELECT value FROM sync_state WHERE key = ?")).bind(key).fetch_optional(db.pool()).await?)
}

pub async fn set_state(db: &Db, key: &str, value: &str) -> Result<()> {
    sqlx::query(&db.sql("INSERT INTO sync_state (key, value) VALUES (?, ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value"))
        .bind(key)
        .bind(value)
        .execute(db.pool())
        .await?;
    Ok(())
}

/// Cursors (table → stamp) stored as JSON under `key`.
pub async fn cursors(db: &Db, key: &str) -> Result<BTreeMap<String, i64>> {
    Ok(state(db, key).await?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default())
}

pub async fn set_cursors(db: &Db, key: &str, c: &BTreeMap<String, i64>) -> Result<()> {
    set_state(db, key, &serde_json::to_string(c).unwrap_or_default()).await
}

/// This PC's code (`S1`), once it is connected to the cloud. Read inside the numbering transaction.
pub(crate) async fn node_code(tx: &mut Tx) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(&tx.sql("SELECT value FROM sync_state WHERE key = 'node.code'")).fetch_optional(&mut *tx.tx).await?)
}

/// The next MRN from this PC's reserved block, moving to the spare block when the first is used up.
/// `None` when no reserved number is left (offline for long): the caller numbers with the PC code instead.
pub(crate) async fn take_mrn(tx: &mut Tx) -> Result<Option<i64>> {
    for _ in 0..2 {
        let up = tx.sql("UPDATE number_sequences SET next_value = next_value + 1 WHERE key = 'mrn' AND scope = '' AND period = '' AND next_value <= last_value RETURNING next_value - 1");
        if let Some(n) = sqlx::query_scalar::<_, i64>(&up).fetch_optional(&mut *tx.tx).await? {
            return Ok(Some(n));
        }
        let spare: Option<String> = sqlx::query_scalar(&tx.sql("SELECT value FROM sync_state WHERE key = 'mrn.spare'")).fetch_optional(&mut *tx.tx).await?;
        let Some((first, last)) = spare.as_deref().and_then(parse_block) else { return Ok(None) };
        let db = tx.db().clone();
        put_block(&mut tx.tx, &db, first, last).await?;
        sqlx::query("DELETE FROM sync_state WHERE key = 'mrn.spare'").execute(&mut *tx.tx).await?;
    }
    Ok(None)
}

fn parse_block(s: &str) -> Option<(i64, i64)> {
    let (a, b) = s.split_once('-')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

async fn put_block(conn: &mut sqlx::AnyConnection, db: &Db, first: i64, last: i64) -> Result<()> {
    sqlx::query(&db.sql(
        "INSERT INTO number_sequences (key, scope, period, next_value, last_value) VALUES ('mrn', '', '', ?, ?) \
         ON CONFLICT (key, scope, period) DO UPDATE SET next_value = excluded.next_value, last_value = excluded.last_value",
    ))
    .bind(first)
    .bind(last)
    .execute(conn)
    .await?;
    Ok(())
}

/// MRNs still reserved for this PC (current block plus the spare one).
pub async fn mrn_left(db: &Db) -> Result<i64> {
    let cur: Option<i64> = sqlx::query_scalar("SELECT last_value - next_value + 1 FROM number_sequences WHERE key = 'mrn' AND scope = '' AND period = ''")
        .fetch_optional(db.pool())
        .await?;
    let spare = state(db, "mrn.spare").await?.as_deref().and_then(parse_block).map(|(a, b)| b - a + 1).unwrap_or(0);
    Ok(cur.unwrap_or(0).max(0) + spare)
}

/// Keep a block the cloud reserved for this PC: in use at once if the current one is used up, else as the spare.
pub async fn add_mrn_block(db: &Db, first: i64, last: i64) -> Result<()> {
    if last < first {
        return Err(StoreError::Invalid("empty MRN block".into()));
    }
    let cur: Option<i64> = sqlx::query_scalar("SELECT last_value - next_value + 1 FROM number_sequences WHERE key = 'mrn' AND scope = '' AND period = ''")
        .fetch_optional(db.pool())
        .await?;
    if cur.unwrap_or(0) > 0 {
        set_state(db, "mrn.spare", &format!("{first}-{last}")).await
    } else {
        let mut conn = db.pool().acquire().await?;
        put_block(&mut conn, db, first, last).await
    }
}

/// Make this database a clinic PC of a cloud company: its code, and no MRNs of its own until the cloud reserves some.
pub async fn become_node(db: &Db, cloud: &str, code: &str, token_sealed: &str) -> Result<()> {
    set_state(db, "cloud.url", cloud).await?;
    set_state(db, "node.code", code).await?;
    set_state(db, "node.token", token_sealed).await?;
    let mut conn = db.pool().acquire().await?;
    put_block(&mut conn, db, 1, 0).await
}

// ---------- the cloud side: connected PCs (`sync_nodes`) ----------

#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
pub struct Node {
    pub id: String,
    pub code: String,
    pub name: String,
    pub device_id: String,
    pub status: String,
    pub created_at: i64,
    pub last_seen_at: Option<i64>,
}

const NODE_COLS: &str = "id, code, name, device_id, status, created_at, last_seen_at";

/// Connect a PC: a new code (`S1`, `S2`…), or the same code again for a PC that connects again. Returns the token,
/// shown once; only its hash is kept.
pub async fn register_node(db: &Db, name: &str, device_id: &str, user_id: Option<&str>) -> Result<(Node, String)> {
    let mut raw = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut raw);
    let token = hex::encode(raw);
    let known: Option<String> = sqlx::query_scalar(&db.sql("SELECT id FROM sync_nodes WHERE device_id = ?")).bind(device_id).fetch_optional(db.pool()).await?;
    let id = match known {
        Some(id) => {
            sqlx::query(&db.sql("UPDATE sync_nodes SET token_hash = ?, name = ?, status = 'active' WHERE id = ?"))
                .bind(token_hash(&token))
                .bind(name)
                .bind(&id)
                .execute(db.pool())
                .await?;
            id
        }
        None => {
            let id = clinicflow_domain::new_id();
            let mut n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sync_nodes").fetch_one(db.pool()).await?;
            loop {
                n += 1;
                let r = sqlx::query(&db.sql(
                    "INSERT INTO sync_nodes (id, code, name, device_id, token_hash, status, created_by, created_at) VALUES (?, ?, ?, ?, ?, 'active', ?, ?)",
                ))
                .bind(&id)
                .bind(format!("S{n}"))
                .bind(name)
                .bind(device_id)
                .bind(token_hash(&token))
                .bind(user_id)
                .bind(now_ms())
                .execute(db.pool())
                .await;
                match r {
                    Ok(_) => break,
                    Err(sqlx::Error::Database(d)) if d.is_unique_violation() && n < 10_000 => continue,
                    Err(e) => return Err(e.into()),
                }
            }
            id
        }
    };
    let node = sqlx::query_as(&db.sql(&format!("SELECT {NODE_COLS} FROM sync_nodes WHERE id = ?"))).bind(&id).fetch_one(db.pool()).await?;
    Ok((node, token))
}

/// The connected PC a token belongs to (and note that it was seen).
pub async fn node_by_token(db: &Db, token: &str) -> Result<Node> {
    let node: Node = sqlx::query_as(&db.sql(&format!("SELECT {NODE_COLS} FROM sync_nodes WHERE token_hash = ? AND status = 'active'")))
        .bind(token_hash(token))
        .fetch_optional(db.pool())
        .await?
        .ok_or(StoreError::NotFound)?;
    sqlx::query(&db.sql("UPDATE sync_nodes SET last_seen_at = ? WHERE id = ?")).bind(now_ms()).bind(&node.id).execute(db.pool()).await?;
    Ok(node)
}

pub async fn nodes(db: &Db) -> Result<Vec<Node>> {
    Ok(sqlx::query_as(&format!("SELECT {NODE_COLS} FROM sync_nodes ORDER BY created_at")).fetch_all(db.pool()).await?)
}

/// Disconnect a PC: its token stops working at once.
pub async fn revoke_node(db: &Db, id: &str) -> Result<()> {
    let n = sqlx::query(&db.sql("UPDATE sync_nodes SET status = 'revoked' WHERE id = ?")).bind(id).execute(db.pool()).await?.rows_affected();
    if n == 0 { Err(StoreError::NotFound) } else { Ok(()) }
}

/// Reserve the next block of MRNs for a PC. The cloud's own MRNs carry on after it, so no number is given twice.
pub async fn reserve_mrn_block(db: &Db, size: i64) -> Result<(i64, i64)> {
    let size = size.clamp(1, 10_000);
    let mut tx = db.begin().await?;
    sqlx::query(&tx.sql(
        "INSERT INTO number_sequences (key, scope, period, next_value, last_value) VALUES ('mrn', '', '', 1, 999999999) ON CONFLICT (key, scope, period) DO NOTHING",
    ))
    .execute(&mut *tx.tx)
    .await?;
    let up = tx.sql("UPDATE number_sequences SET next_value = next_value + ? WHERE key = 'mrn' AND scope = '' AND period = '' AND next_value + ? - 1 <= last_value RETURNING next_value - ?");
    let first: Option<i64> = sqlx::query_scalar(&up).bind(size).bind(size).bind(size).fetch_optional(&mut *tx.tx).await?;
    let first = first.ok_or_else(|| StoreError::Conflict("number series mrn is used up".into()))?;
    tx.commit().await?;
    Ok((first, first + size - 1))
}

// ---------- rows that need a person ----------

#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
pub struct Issue {
    pub id: String,
    pub table_name: String,
    pub row_key: String,
    pub problem: String,
    pub origin_device: Option<String>,
    pub at: i64,
}

pub async fn open_issues(db: &Db) -> Result<Vec<Issue>> {
    Ok(sqlx::query_as("SELECT id, table_name, row_key, problem, origin_device, at FROM sync_issues WHERE resolved_at IS NULL ORDER BY at DESC LIMIT 100")
        .fetch_all(db.pool())
        .await?)
}

pub async fn resolve_issue(db: &Db, id: &str) -> Result<()> {
    sqlx::query(&db.sql("UPDATE sync_issues SET resolved_at = ? WHERE id = ?")).bind(now_ms()).bind(id).execute(db.pool()).await?;
    Ok(())
}

// ---------- the protocol ----------

pub type Row = Map<String, Value>;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PushBody {
    pub schema: i64,
    pub tables: BTreeMap<String, Vec<Row>>,
    /// WhatsApp jobs queued on the PC; the cloud sends them (only it holds the WhatsApp connection).
    #[serde(default)]
    pub jobs: Vec<Job>,
}

/// An outbox job handed from a PC to the cloud.
#[derive(Clone, Debug, Default, Serialize, Deserialize, sqlx::FromRow)]
pub struct Job {
    pub id: String,
    pub kind: String,
    pub dedupe_key: String,
    pub payload: String,
}

/// Jobs a clinic PC hands to the cloud instead of carrying out itself.
pub fn handed_to_cloud(kind: &str) -> bool {
    kind.starts_with("whatsapp.")
}

/// True on a clinic PC connected to ClinicFlow online.
pub async fn is_node(db: &Db) -> Result<bool> {
    Ok(state(db, "node.code").await?.is_some())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PullBody {
    pub schema: i64,
    pub cursors: BTreeMap<String, i64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PullReply {
    pub tables: BTreeMap<String, Vec<Row>>,
    /// Where each table got to; send them back next time.
    pub cursors: BTreeMap<String, i64>,
    /// More rows are waiting: pull again at once.
    pub more: bool,
}

fn same_schema(schema: i64) -> Result<()> {
    match schema.cmp(&schema_version()) {
        std::cmp::Ordering::Equal => Ok(()),
        std::cmp::Ordering::Less => Err(StoreError::Conflict("This ClinicFlow app is older than the cloud. Update it to keep syncing.".into())),
        std::cmp::Ordering::Greater => Err(StoreError::Conflict("The cloud is being updated. Sync carries on when it is done.".into())),
    }
}

/// Cloud: take a PC's changes, all in one transaction. A PC may only send rows it changed itself.
pub async fn serve_push(db: &Db, node: &Node, body: &PushBody) -> Result<Applied> {
    same_schema(body.schema)?;
    let tables = tables(db).await?;
    let mut tx = db.begin().await?;
    let mut out = Applied::default();
    for (name, rows) in &body.tables {
        let t = tables.get(name).ok_or_else(|| StoreError::Invalid(format!("{name} is not a synced table")))?;
        if rows.iter().any(|r| r.get("updated_by_device").and_then(Value::as_str) != Some(node.device_id.as_str())) {
            return Err(StoreError::Invalid(format!("{name}: a PC can only send its own changes")));
        }
        out.add(&apply(&mut tx, t, rows).await?);
    }
    for j in &body.jobs {
        if !handed_to_cloud(&j.kind) {
            return Err(StoreError::Invalid(format!("{}: not a job the cloud carries out", j.kind)));
        }
        let payload: Value = serde_json::from_str(&j.payload).map_err(|_| StoreError::Invalid("bad job payload".into()))?;
        crate::outbox::enqueue(&mut tx, &j.kind, &j.dedupe_key, &payload).await?;
    }
    tx.commit().await?;
    if body.tables.contains_key("stock_movements") {
        settle_stock(db).await?;
    }
    Ok(out)
}

/// Cloud: changes a PC has not seen, made anywhere but on that PC, up to [`PAGE`] rows per table.
pub async fn serve_pull(db: &Db, node: &Node, body: &PullBody) -> Result<PullReply> {
    same_schema(body.schema)?;
    let mut out = PullReply::default();
    let mut total = 0usize;
    for (name, t) in tables(db).await? {
        let since = body.cursors.get(&name).copied().unwrap_or(0);
        if total >= 4 * PAGE as usize {
            out.more = true;
            break;
        }
        let (rows, last) = changed(db, &t, since, Rows::NotMadeBy(&node.device_id), PAGE).await?;
        if rows.len() as i64 >= PAGE {
            out.more = true;
        }
        total += rows.len();
        out.cursors.insert(name.clone(), last.unwrap_or(since));
        if !rows.is_empty() {
            out.tables.insert(name, rows);
        }
    }
    Ok(out)
}

/// How the PC reaches the cloud (HTTP in the app; direct calls in tests).
pub trait Link: Sync {
    fn push(&self, body: &PushBody) -> impl std::future::Future<Output = Result<Applied>> + Send;
    fn pull(&self, body: &PullBody) -> impl std::future::Future<Output = Result<PullReply>> + Send;
    fn mrn_block(&self) -> impl std::future::Future<Output = Result<(i64, i64)>> + Send;
}

/// What one round did.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Report {
    pub sent: i64,
    /// WhatsApp jobs handed to the cloud.
    #[serde(default)]
    pub jobs: i64,
    pub received: Applied,
    pub mrn_left: i64,
}

/// PC: one sync round. Send this PC's changes, take the cloud's, and top up the reserved MRNs. Progress is saved
/// after every batch, so a round cut short (the internet dropped) carries on where it stopped.
pub async fn round<L: Link>(db: &Db, link: &L) -> Result<Report> {
    let mut report = Report::default();
    let tables = tables(db).await?;
    let me = db.device_id().to_owned();

    // Push.
    let mut sent = cursors(db, "push.cursors").await?;
    let mut from: BTreeMap<String, i64> = sent.iter().map(|(k, v)| (k.clone(), (v - OVERLAP).max(0))).collect();
    loop {
        let mut body = PushBody { schema: schema_version(), ..Default::default() };
        let mut reached = BTreeMap::new();
        let mut full = false;
        for (name, t) in &tables {
            let (rows, last) = changed(db, t, from.get(name).copied().unwrap_or(0), Rows::MadeBy(&me), PAGE).await?;
            full |= rows.len() as i64 >= PAGE;
            if let Some(last) = last {
                reached.insert(name.clone(), last);
                report.sent += rows.len() as i64;
                body.tables.insert(name.clone(), rows);
            }
        }
        if body.tables.is_empty() {
            break;
        }
        link.push(&body).await?;
        for (name, last) in reached {
            let keep = sent.get(&name).copied().unwrap_or(0).max(last);
            sent.insert(name.clone(), keep);
            from.insert(name, last);
        }
        set_cursors(db, "push.cursors", &sent).await?;
        if !full {
            break;
        }
    }
    // WhatsApp jobs, after the rows they refer to (a message to send) are already online.
    loop {
        let jobs: Vec<Job> = sqlx::query_as(
            "SELECT id, kind, dedupe_key, payload FROM outbox WHERE status IN ('pending', 'retry') AND kind LIKE 'whatsapp.%' ORDER BY created_at LIMIT 200",
        )
        .fetch_all(db.pool())
        .await?;
        if jobs.is_empty() {
            break;
        }
        link.push(&PushBody { schema: schema_version(), tables: BTreeMap::new(), jobs: jobs.clone() }).await?;
        for j in &jobs {
            sqlx::query(&db.sql("UPDATE outbox SET status = 'done', done_at = ?, last_error = 'handed to ClinicFlow online' WHERE id = ?"))
                .bind(now_ms())
                .bind(&j.id)
                .execute(db.pool())
                .await?;
        }
        report.jobs += jobs.len() as i64;
    }
    set_state(db, "push.at", &now_ms().to_string()).await?;

    // Pull.
    let mut got = cursors(db, "pull.cursors").await?;
    let mut ask: BTreeMap<String, i64> = got.iter().map(|(k, v)| (k.clone(), (v - OVERLAP).max(0))).collect();
    for _ in 0..10_000 {
        let reply = link.pull(&PullBody { schema: schema_version(), cursors: ask.clone() }).await?;
        let mut tx = db.begin().await?;
        for (name, rows) in &reply.tables {
            if let Some(t) = tables.get(name) {
                report.received.add(&apply(&mut tx, t, rows).await?);
            }
        }
        tx.commit().await?;
        for (name, c) in &reply.cursors {
            ask.insert(name.clone(), *c);
            let keep = got.get(name).copied().unwrap_or(0).max(*c);
            got.insert(name.clone(), keep);
        }
        set_cursors(db, "pull.cursors", &got).await?;
        if !reply.more {
            break;
        }
    }
    set_state(db, "pull.at", &now_ms().to_string()).await?;
    settle_stock(db).await?;

    // Reserved MRNs.
    if mrn_left(db).await? < MRN_LOW && state(db, "mrn.spare").await?.is_none() {
        let (first, last) = link.mrn_block().await?;
        add_mrn_block(db, first, last).await?;
    }
    report.mrn_left = mrn_left(db).await?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    /// A table made for syncing but without `synced_at` is silently left out of sync.
    #[test]
    fn every_table_meant_to_sync_does() {
        let mut tables: BTreeMap<String, String> = BTreeMap::new();
        for (_, sql) in crate::migrate::TENANT {
            for part in sql.split("CREATE TABLE IF NOT EXISTS ").skip(1) {
                let (name, body) = part.split_once(" (").unwrap();
                tables.insert(name.into(), body.split_once("\n);").map(|b| b.0).unwrap_or(body).into());
            }
            for part in sql.split("ALTER TABLE ").skip(1) {
                let (name, change) = part.split_once(' ').unwrap();
                tables.get_mut(name).unwrap().push_str(change.split(';').next().unwrap());
            }
        }
        let left_out: Vec<&String> = tables.iter().filter(|(_, b)| b.contains("updated_by_device") && !b.contains("synced_at")).map(|(n, _)| n).collect();
        assert!(left_out.is_empty(), "never synced: {left_out:?}");
        assert!(tables.len() > 90);
    }
}
