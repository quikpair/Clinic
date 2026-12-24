//! A central store that buys for the other clinics (today's spec §88–90; mock-up central-store.html, port step 7h).
//! One clinic's pharmacy is chosen as the central store. It sees which clinics are short and makes their transfers,
//! then what it must buy itself for those transfers and its own level. Levels can differ from clinic to clinic.

use super::lab::{V, insert, update};
use super::purchasing::{self, OrderIn, OrderLine};
use super::transfers::{self, Line, ON_SHELF, Place, TransferIn, Who};
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::new_id;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const CENTRAL: &str = "pharmacy.central_clinic";

/// A medicine's reorder level at a clinic (binds the clinic): the clinic's own, else the medicine's.
pub(crate) const LEVEL: &str = "COALESCE((SELECT x.reorder_level FROM stock_levels x WHERE x.medicine_id = m.id AND x.clinic_id = ? AND x.deleted_at IS NULL \
     ORDER BY x.id DESC LIMIT 1), m.reorder_level)";
/// How far that clinic fills it up, when it says so (binds the clinic).
pub(crate) const REFILL: &str =
    "(SELECT x.refill_to FROM stock_levels x WHERE x.medicine_id = m.id AND x.clinic_id = ? AND x.deleted_at IS NULL ORDER BY x.id DESC LIMIT 1)";

pub async fn set_level(tx: &mut Tx, clinic_id: &str, medicine_id: &str, level: i64, refill_to: Option<i64>) -> Result<()> {
    if !(0..=1_000_000).contains(&level) {
        return Err(StoreError::Invalid("Reorder at: a number of units, 0 for never".into()));
    }
    if refill_to.is_some_and(|r| r <= level || r > 10_000_000) {
        return Err(StoreError::Invalid("Fill up to: more than the reorder level".into()));
    }
    let known: i64 = sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM medicines WHERE id = ? AND deleted_at IS NULL"))
        .bind(medicine_id)
        .fetch_one(&mut *tx.tx)
        .await?;
    if known == 0 {
        return Err(StoreError::NotFound);
    }
    let old: Option<String> =
        sqlx::query_scalar(&tx.sql("SELECT id FROM stock_levels WHERE clinic_id = ? AND medicine_id = ? AND deleted_at IS NULL ORDER BY id DESC LIMIT 1"))
            .bind(clinic_id)
            .bind(medicine_id)
            .fetch_optional(&mut *tx.tx)
            .await?;
    let cols = [("reorder_level", V::N(Some(level))), ("refill_to", V::N(refill_to))];
    match old {
        Some(id) => update(tx, "stock_levels", &id, &cols).await,
        None => {
            let mut all = vec![("clinic_id", V::T(Some(clinic_id))), ("medicine_id", V::T(Some(medicine_id)))];
            all.extend(cols);
            insert(tx, "stock_levels", &new_id(), &all).await
        }
    }
}

/// Choose the clinic whose pharmacy is the central store; None for no central store.
pub async fn choose(tx: &mut Tx, clinic_id: Option<&str>) -> Result<()> {
    if let Some(c) = clinic_id {
        let known: i64 = sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM clinics WHERE id = ? AND deleted_at IS NULL"))
            .bind(c)
            .fetch_one(&mut *tx.tx)
            .await?;
        if known == 0 {
            return Err(StoreError::Invalid("Pick the clinic".into()));
        }
    }
    tx.set_setting(CENTRAL, clinic_id.unwrap_or("")).await
}

async fn central(db: &Db, clinics: &[Place]) -> Result<Option<Place>> {
    let v: Option<String> = sqlx::query_scalar(&db.sql("SELECT value FROM organization_settings WHERE key = ? AND deleted_at IS NULL"))
        .bind(CENTRAL)
        .fetch_optional(db.pool())
        .await?;
    let id = v.map(|v| serde_json::from_str::<String>(&v).unwrap_or(v)).unwrap_or_default();
    Ok(clinics.iter().find(|c| c.id == id).cloned())
}

/// One medicine at one clinic, in units.
#[derive(Debug, Clone, sqlx::FromRow)]
struct State {
    id: String,
    name: String,
    form: String,
    pack_size: i64,
    level: i64,
    refill_to: Option<i64>,
    on_shelf: i64,
    /// From suppliers, drafts included.
    on_order: i64,
    /// Asked for or on the way from other clinics.
    coming: i64,
    /// Asked for by other clinics and not sent yet.
    promised: i64,
}

impl State {
    fn have(&self) -> i64 {
        self.on_shelf + self.on_order + self.coming - self.promised
    }
    /// Units to get, in whole packs; 0 when there is enough.
    fn short(&self) -> i64 {
        let have = self.have();
        if have >= 0 && (self.level < 1 || have > self.level) {
            return 0;
        }
        let want = self.refill_to.unwrap_or(2 * self.level).max(0) - have;
        let pack = self.pack_size.max(1);
        (want.max(0) + pack - 1) / pack * pack
    }
}

async fn states(db: &Db, clinic: &str) -> Result<Vec<State>> {
    let moving = |side: &str| {
        format!(
            "COALESCE((SELECT SUM(i.quantity) FROM stock_transfer_items i JOIN stock_transfers t ON t.id = i.transfer_id \
             WHERE i.medicine_id = m.id AND i.deleted_at IS NULL AND t.deleted_at IS NULL AND t.status IN ('requested', 'approved') AND t.{side} = ?), 0)"
        )
    };
    let sql = format!(
        "SELECT m.id, m.name, m.form, m.pack_size, {LEVEL} AS level, {REFILL} AS refill_to, {ON_SHELF} AS on_shelf, \
         CAST(COALESCE((SELECT SUM((i.packs - i.received_packs) * m.pack_size) FROM purchase_order_items i JOIN purchase_orders o ON o.id = i.order_id \
            WHERE i.medicine_id = m.id AND i.deleted_at IS NULL AND i.packs > i.received_packs AND o.deleted_at IS NULL AND o.clinic_id = ? \
            AND o.status IN ('draft', 'waiting', 'approved', 'partly_received')), 0) AS BIGINT) AS on_order, \
         CAST({} + COALESCE((SELECT SUM(x.sent) FROM stock_transfer_batches x JOIN stock_transfers t ON t.id = x.transfer_id \
            WHERE x.medicine_id = m.id AND x.deleted_at IS NULL AND t.status = 'sent' AND t.to_clinic_id = ?), 0) AS BIGINT) AS coming, \
         CAST({} AS BIGINT) AS promised \
         FROM medicines m WHERE m.is_active = 1 AND m.deleted_at IS NULL ORDER BY m.name",
        moving("to_clinic_id"),
        moving("from_clinic_id"),
    );
    Ok(sqlx::query_as(&db.sql(&sql))
        .bind(clinic)
        .bind(clinic)
        .bind(clinic)
        .bind(today())
        .bind(clinic)
        .bind(clinic)
        .bind(clinic)
        .bind(clinic)
        .fetch_all(db.pool())
        .await?)
}

#[derive(Debug, Clone, Serialize)]
pub struct Need {
    pub medicine_id: String,
    pub name: String,
    pub form: String,
    pub pack_size: i64,
    pub on_shelf: i64,
    pub coming: i64,
    pub level: i64,
    pub ask: i64,
    /// What the central store can still give.
    pub central_has: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Branch {
    pub clinic: Place,
    pub lines: Vec<Need>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Buy {
    pub medicine_id: String,
    pub name: String,
    pub form: String,
    pub pack_size: i64,
    pub on_shelf: i64,
    pub on_order: i64,
    pub promised: i64,
    pub packs: i64,
    pub supplier_id: Option<String>,
    pub cost_per_pack: Option<i64>,
}

/// What the central store sent in the last 30 days that has been received.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Month {
    pub transfers: i64,
    /// Of what was asked, the part that came, in per cent.
    pub came_pct: i64,
    /// From asking to receiving, the middle one.
    pub hours: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Overview {
    pub clinics: Vec<Place>,
    pub central: Option<Place>,
    /// This person works at the central store (or for every clinic).
    pub mine: bool,
    pub branches: Vec<Branch>,
    pub buy: Vec<Buy>,
    pub month: Month,
}

pub async fn overview(db: &Db, who: Who<'_>) -> Result<Overview> {
    let clinics: Vec<Place> = sqlx::query_as("SELECT id, name FROM clinics WHERE deleted_at IS NULL ORDER BY name").fetch_all(db.pool()).await?;
    let mut out = Overview { central: central(db, &clinics).await?, clinics, mine: false, branches: vec![], buy: vec![], month: Month::default() };
    let Some(c) = out.central.clone().filter(|c| who.at(&c.id)) else { return Ok(out) };
    out.mine = true;
    let store = states(db, &c.id).await?;
    let free: BTreeMap<&str, i64> = store.iter().map(|s| (s.id.as_str(), (s.on_shelf - s.promised).max(0))).collect();
    for b in out.clinics.iter().filter(|b| b.id != c.id) {
        let lines: Vec<Need> = states(db, &b.id)
            .await?
            .into_iter()
            .filter(|s| s.short() > 0)
            .map(|s| Need {
                ask: s.short(),
                central_has: free.get(s.id.as_str()).copied().unwrap_or(0),
                coming: s.on_order + s.coming,
                medicine_id: s.id,
                name: s.name,
                form: s.form,
                pack_size: s.pack_size,
                on_shelf: s.on_shelf,
                level: s.level,
            })
            .collect();
        if !lines.is_empty() {
            out.branches.push(Branch { clinic: b.clone(), lines });
        }
    }
    for s in store.into_iter().filter(|s| s.short() > 0) {
        let last = purchasing::last_supplier(db, &s.id).await?;
        out.buy.push(Buy {
            packs: s.short() / s.pack_size.max(1),
            supplier_id: last.as_ref().and_then(|l| l.0.clone()),
            cost_per_pack: last.map(|l| l.2),
            on_order: s.on_order + s.coming,
            medicine_id: s.id,
            name: s.name,
            form: s.form,
            pack_size: s.pack_size,
            on_shelf: s.on_shelf,
            promised: s.promised,
        });
    }
    let done: Vec<(i64, i64, i64)> = sqlx::query_as(&db.sql(
        "SELECT CAST(t.received_at - t.created_at AS BIGINT), \
         CAST(COALESCE((SELECT SUM(i.quantity) FROM stock_transfer_items i WHERE i.transfer_id = t.id AND i.deleted_at IS NULL), 0) AS BIGINT), \
         CAST(COALESCE((SELECT SUM(b.received) FROM stock_transfer_batches b WHERE b.transfer_id = t.id AND b.deleted_at IS NULL), 0) AS BIGINT) \
         FROM stock_transfers t WHERE t.from_clinic_id = ? AND t.status = 'received' AND t.received_at >= ? AND t.deleted_at IS NULL ORDER BY 1",
    ))
    .bind(&c.id)
    .bind(now_ms() - 30 * 86_400_000)
    .fetch_all(db.pool())
    .await?;
    if !done.is_empty() {
        let (asked, came) = done.iter().fold((0, 0), |(a, c), d| (a + d.1, c + d.2));
        out.month = Month { transfers: done.len() as i64, came_pct: came * 100 / asked.max(1), hours: done[done.len() / 2].0 / 3_600_000 };
    }
    Ok(out)
}

async fn central_in(tx: &mut Tx, who: Who<'_>) -> Result<String> {
    let id = tx.setting(CENTRAL).await?.filter(|c| !c.is_empty()).ok_or_else(|| StoreError::Invalid("Choose the central store first".into()))?;
    if who.at(&id) { Ok(id) } else { Err(StoreError::Invalid("Only the central store does this".into())) }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Give {
    pub clinic_id: String,
    pub medicine_id: String,
    pub quantity: i64,
}

/// One transfer for each clinic from the central store, for the chosen lines.
pub async fn supply(tx: &mut Tx, lines: &[Give], who: Who<'_>) -> Result<Vec<String>> {
    let from = central_in(tx, who).await?;
    if lines.is_empty() {
        return Err(StoreError::Invalid("Tick what to send".into()));
    }
    let mut by: BTreeMap<&str, Vec<Line>> = BTreeMap::new();
    for l in lines {
        by.entry(&l.clinic_id).or_default().push(Line { medicine_id: l.medicine_id.clone(), quantity: l.quantity });
    }
    let mut made = vec![];
    for (to, lines) in by {
        let t = TransferIn { from_clinic_id: from.clone(), to_clinic_id: to.into(), lines, notes: None };
        made.push(transfers::create(tx, &t, who).await?);
    }
    Ok(made)
}

#[derive(Debug, Clone, Deserialize)]
pub struct BuyLine {
    pub medicine_id: String,
    pub supplier_id: String,
    pub packs: i64,
    pub cost_per_pack: i64,
}

/// One draft order for each supplier, delivered to the central store.
pub async fn order(tx: &mut Tx, lines: &[BuyLine], who: Who<'_>) -> Result<Vec<String>> {
    let clinic = central_in(tx, who).await?;
    if lines.is_empty() {
        return Err(StoreError::Invalid("Tick what to buy".into()));
    }
    let mut by: BTreeMap<&str, Vec<OrderLine>> = BTreeMap::new();
    for l in lines {
        by.entry(&l.supplier_id).or_default().push(OrderLine { medicine_id: l.medicine_id.clone(), packs: l.packs, cost_per_pack: l.cost_per_pack });
    }
    let mut made = vec![];
    for (supplier, lines) in by {
        let o = OrderIn { supplier_id: supplier.into(), lines, notes: None };
        made.push(purchasing::save(tx, None, &clinic, &o, who.user_id).await?);
    }
    Ok(made)
}
