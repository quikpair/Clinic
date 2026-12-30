//! Plans with limits and ClinicFlow's own bills (today's docs/subscriptions.md; mock-up plans-export-help.html).
//! A company keeps a copy of what it agreed to, so changing a plan never changes its companies. A company without a
//! plan has no limits. Patients and bookings only warn when they pass their limit: nobody is turned away at the desk.

use crate::addons::{self, CompanyAddon};
use crate::platform::audit;
use crate::repo::admin::{Usage, usage};
use crate::tenants::{Tenant, Tenants};
use crate::{Db, Result, StoreError, now_ms, today};
use clinicflow_domain::booking::add_days;
use serde::{Deserialize, Serialize};

/// None: no limit.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    pub clinics: Option<i64>,
    pub doctors: Option<i64>,
    pub staff: Option<i64>,
    pub screens: Option<i64>,
    pub whatsapp: Option<i64>,
    pub patients: Option<i64>,
    pub bookings: Option<i64>,
}

#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
struct PlanRow {
    id: String,
    name: String,
    price: i64,
    modules: String,
    limits: String,
    trial_days: i64,
    is_public: i64,
    is_active: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub price: i64,
    pub modules: String,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub trial_days: i64,
    #[serde(default)]
    pub is_public: bool,
    #[serde(default)]
    pub is_active: bool,
}

/// What a company has, or will have when its month ends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Agreed {
    pub plan_id: String,
    pub name: String,
    pub price: i64,
    pub modules: String,
    pub limits: Limits,
}

#[derive(Clone, Debug, Serialize)]
pub struct Subscription {
    pub plan: Option<Agreed>,
    pub trial_until: Option<String>,
    pub period_start: Option<String>,
    pub period_end: Option<String>,
    pub next: Option<Agreed>,
    pub addons: Vec<CompanyAddon>,
    /// The plan's limits with the add-ons on top.
    pub limits: Limits,
    /// The plan and its add-ons, for a month.
    pub monthly: i64,
}

#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
pub struct Bill {
    pub id: String,
    pub tenant_id: String,
    pub company: String,
    pub number: String,
    pub plan_name: String,
    pub period_start: String,
    pub period_end: String,
    pub amount: i64,
    pub status: String,
    pub due_on: String,
    pub paid_at: Option<i64>,
    pub reference: Option<String>,
    #[serde(skip)]
    pub link_id: Option<String>,
    #[serde(skip)]
    pub link_url: Option<String>,
    #[serde(skip)]
    pub link_until: Option<i64>,
}

const BILL: &str = "SELECT b.id, b.tenant_id, t.name AS company, b.number, b.plan_name, b.period_start, b.period_end, b.amount, b.status, b.due_on, \
     b.paid_at, b.reference, b.link_id, b.link_url, b.link_until FROM company_bills b JOIN tenants t ON t.id = b.tenant_id";

const DUE_DAYS: i64 = 7;

/// Today's plans, to start from (super admin changes them).
type Start = (&'static str, i64, &'static str, [Option<i64>; 7], i64, bool);
const START: [Start; 5] = [
    ("Booking", 1499, "booking,whatsapp,patient_portal", [Some(1), None, Some(3), Some(0), Some(1), Some(5_000), Some(1_000)], 14, true),
    ("Reception", 3999, "booking,reception,whatsapp,patient_portal", [Some(1), Some(5), Some(8), Some(2), Some(1), Some(10_000), Some(2_500)], 14, true),
    (
        "Clinic",
        9999,
        "booking,reception,billing,whatsapp,patient_portal",
        [Some(3), Some(20), Some(38), Some(6), Some(2), Some(25_000), Some(10_000)],
        14,
        true,
    ),
    (
        "Full Healthcare",
        29999,
        "booking,reception,billing,pharmacy,laboratory,radiology,whatsapp,patient_portal",
        [Some(10), Some(50), Some(137), Some(30), Some(5), Some(100_000), Some(50_000)],
        0,
        true,
    ),
    ("Enterprise", 0, "booking,reception,billing,pharmacy,laboratory,radiology,whatsapp,patient_portal,interoperability,abdm", [None; 7], 0, false),
];

async fn start(c: &Db) -> Result<()> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM plans").fetch_one(c.pool()).await?;
    if n > 0 {
        return Ok(());
    }
    for (i, (name, price, modules, l, trial_days, is_public)) in START.into_iter().enumerate() {
        let limits = Limits { clinics: l[0], doctors: l[1], staff: l[2], screens: l[3], whatsapp: l[4], patients: l[5], bookings: l[6] };
        // A fixed id, so two servers starting at once write one row.
        let id = format!("start-{i}");
        let p = Plan { id, name: name.into(), price: price * 100, modules: modules.into(), limits, trial_days, is_public, is_active: true };
        write(c, &p, i as i64, true).await?;
    }
    Ok(())
}

async fn write(c: &Db, p: &Plan, sort: i64, new: bool) -> Result<()> {
    let q = if new {
        "INSERT INTO plans (name, price, modules, limits, trial_days, is_public, is_active, updated_at, id, sort) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT (id) DO NOTHING"
    } else {
        "UPDATE plans SET name = ?, price = ?, modules = ?, limits = ?, trial_days = ?, is_public = ?, is_active = ?, updated_at = ? WHERE id = ?"
    };
    let q = c.sql(q);
    let q = sqlx::query(&q)
        .bind(p.name.trim())
        .bind(p.price)
        .bind(&p.modules)
        .bind(serde_json::to_string(&p.limits).unwrap_or_default())
        .bind(p.trial_days)
        .bind(i64::from(p.is_public))
        .bind(i64::from(p.is_active))
        .bind(now_ms())
        .bind(&p.id);
    if new { q.bind(sort) } else { q }.execute(c.pool()).await?;
    Ok(())
}

fn check_limits(l: &Limits) -> Result<()> {
    let bad = [l.clinics, l.doctors, l.staff, l.screens, l.whatsapp, l.patients, l.bookings].into_iter().flatten().any(|n| !(0..=100_000_000).contains(&n));
    if bad { Err(StoreError::Invalid("A limit is a number, or empty for no limit".into())) } else { Ok(()) }
}

fn check_price(p: i64) -> Result<()> {
    if (0..=1_000_000_000).contains(&p) { Ok(()) } else { Err(StoreError::Invalid("Check the price".into())) }
}

pub async fn list(c: &Db) -> Result<Vec<Plan>> {
    start(c).await?;
    let rows: Vec<PlanRow> =
        sqlx::query_as("SELECT id, name, price, modules, limits, trial_days, is_public, is_active FROM plans ORDER BY sort, name").fetch_all(c.pool()).await?;
    Ok(rows
        .into_iter()
        .map(|r| Plan {
            limits: serde_json::from_str(&r.limits).unwrap_or_default(),
            id: r.id,
            name: r.name,
            price: r.price,
            modules: r.modules,
            trial_days: r.trial_days,
            is_public: r.is_public == 1,
            is_active: r.is_active == 1,
        })
        .collect())
}

pub async fn save(c: &Db, id: Option<&str>, p: &Plan, admin: &str) -> Result<String> {
    if p.name.trim().is_empty() || p.name.len() > 60 {
        return Err(StoreError::Invalid("Name the plan".into()));
    }
    check_price(p.price)?;
    check_limits(&p.limits)?;
    if !(0..=365).contains(&p.trial_days) {
        return Err(StoreError::Invalid("Free days are 0 to 365".into()));
    }
    let all = list(c).await?;
    if all.iter().any(|x| Some(x.id.as_str()) != id && x.name.eq_ignore_ascii_case(p.name.trim())) {
        return Err(StoreError::Conflict(format!("There is already a plan called {}", p.name.trim())));
    }
    let known = id.map(|i| all.iter().any(|x| x.id == i));
    if known == Some(false) {
        return Err(StoreError::NotFound);
    }
    let p = Plan { id: id.map(str::to_owned).unwrap_or_else(clinicflow_domain::new_id), ..p.clone() };
    write(c, &p, all.len() as i64, id.is_none()).await?;
    audit(c, Some(admin), "plan.save", None, p.name.trim()).await?;
    Ok(p.id)
}

#[derive(sqlx::FromRow)]
struct SubRow {
    plan_id: Option<String>,
    plan_name: Option<String>,
    plan_price: Option<i64>,
    plan_limits: Option<String>,
    plan_modules: Option<String>,
    modules: String,
    trial_until: Option<String>,
    period_start: Option<String>,
    period_end: Option<String>,
    plan_next: Option<String>,
}

pub async fn of(c: &Db, t: &Tenant) -> Result<Subscription> {
    let r: SubRow = sqlx::query_as(&c.sql(
        "SELECT plan_id, plan_name, plan_price, plan_limits, plan_modules, modules, trial_until, period_start, period_end, plan_next FROM tenants WHERE id = ?",
    ))
    .bind(&t.id)
    .fetch_optional(c.pool())
    .await?
    .ok_or(StoreError::NotFound)?;
    let plan = r.plan_id.map(|plan_id| Agreed {
        plan_id,
        name: r.plan_name.unwrap_or_default(),
        price: r.plan_price.unwrap_or(0),
        modules: r.plan_modules.unwrap_or(r.modules),
        limits: r.plan_limits.and_then(|l| serde_json::from_str(&l).ok()).unwrap_or_default(),
    });
    let addons = addons::of(c, &t.id).await?;
    Ok(Subscription {
        limits: plan.as_ref().map(|p| addons::raised(&p.limits, &addons)).unwrap_or_default(),
        monthly: plan.as_ref().map_or(0, |p| p.price) + addons::monthly(&addons),
        plan,
        trial_until: r.trial_until,
        period_start: r.period_start,
        period_end: r.period_end,
        next: r.plan_next.and_then(|n| serde_json::from_str(&n).ok()),
        addons,
    })
}

/// The same day next month (days 29 to 31 start on the 28th, so months never drift).
pub fn next_month(date: &str) -> String {
    let (y, m): (i64, i64) = (date.get(..4).and_then(|v| v.parse().ok()).unwrap_or(2000), date.get(5..7).and_then(|v| v.parse().ok()).unwrap_or(1));
    let d = date.get(8..10).and_then(|v| v.parse::<i64>().ok()).unwrap_or(1).min(28);
    let (y, m) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    format!("{y:04}-{m:02}-{d:02}")
}

/// What is above its limit now, in words. Patients and bookings only warn, so they never stop a change of plan.
pub fn over(u: &Usage, l: &Limits) -> Vec<String> {
    let hard = [
        ("clinics", u.clinics, l.clinics),
        ("doctors", u.doctors, l.doctors),
        ("staff", u.staff, l.staff),
        ("TVs and kiosks", u.screens, l.screens),
        ("WhatsApp numbers", u.whatsapp_numbers, l.whatsapp),
    ];
    hard.into_iter().filter_map(|(what, used, max)| max.filter(|m| used > *m).map(|m| format!("{used} {what}, the plan has {m}"))).collect()
}

/// One more clinic, doctor, member of staff or screen: does the plan have room?
pub async fn room(c: &Db, t: &Tenant, db: &Db, what: &str) -> Result<()> {
    let s = of(c, t).await?;
    let (Some(plan), limits) = (s.plan, s.limits) else { return Ok(()) };
    let u = usage(db).await?;
    let (used, max, words) = match what {
        "clinics" => (u.clinics, limits.clinics, "clinics"),
        "doctors" => (u.doctors, limits.doctors, "doctors"),
        "staff" => (u.staff, limits.staff, "staff with access"),
        "screens" => (u.screens, limits.screens, "TVs and kiosks"),
        _ => return Ok(()),
    };
    match max {
        Some(m) if used >= m => Err(StoreError::Conflict(format!(
            "Your plan ({}) has {m} {words}, and all are in use. A company administrator can ask for more in Settings, Plan.",
            plan.name
        ))),
        _ => Ok(()),
    }
}

async fn apply(tenants: &Tenants, t: &Tenant, a: &Agreed) -> Result<()> {
    let c = tenants.control();
    sqlx::query(&c.sql("UPDATE tenants SET plan_id = ?, plan_name = ?, plan_price = ?, plan_limits = ?, plan_next = NULL WHERE id = ?"))
        .bind(&a.plan_id)
        .bind(&a.name)
        .bind(a.price)
        .bind(serde_json::to_string(&a.limits).unwrap_or_default())
        .bind(&t.id)
        .execute(c.pool())
        .await?;
    addons::settle(c, t, &a.modules, &a.limits).await
}

/// Super admin › Company › Plan. `later`: when the month ends. The first plan starts its free days and its first month.
pub async fn put_on(tenants: &Tenants, id: &str, a: &Agreed, later: bool, admin: &str) -> Result<()> {
    let c = tenants.control();
    check_price(a.price)?;
    check_limits(&a.limits)?;
    let plan = list(c).await?.into_iter().find(|p| p.id == a.plan_id).ok_or(StoreError::NotFound)?;
    let a = Agreed { name: plan.name.clone(), ..a.clone() };
    let t = tenants.by_id(id).await?;
    let now = of(c, &t).await?;
    let detail = format!("{}, {} a month", a.name, clinicflow_domain::money::Paise(a.price));
    if later {
        if now.period_end.is_none() {
            return Err(StoreError::Invalid("The company has no plan yet, so this one starts now".into()));
        }
        sqlx::query(&c.sql("UPDATE tenants SET plan_next = ? WHERE id = ?"))
            .bind(serde_json::to_string(&a).unwrap_or_default())
            .bind(id)
            .execute(c.pool())
            .await?;
        return audit(c, Some(admin), "plan.next", Some(id), &detail).await;
    }
    let above = over(&usage(&tenants.db(&t).await?).await?, &addons::raised(&a.limits, &now.addons));
    if !above.is_empty() {
        return Err(StoreError::Conflict(format!("The company uses more than this: {}. Raise the limit, or start it when the month ends.", above.join("; "))));
    }
    apply(tenants, &t, &a).await?;
    if now.period_end.is_none() {
        let from = today();
        let free = (plan.trial_days > 0).then(|| add_days(&from, plan.trial_days)).flatten();
        // The first month to pay for starts after the free days.
        let end = free.clone().unwrap_or_else(|| next_month(&from));
        sqlx::query(&c.sql("UPDATE tenants SET trial_until = ?, period_start = ?, period_end = ? WHERE id = ?"))
            .bind(free)
            .bind(from)
            .bind(end)
            .bind(id)
            .execute(c.pool())
            .await?;
    }
    audit(c, Some(admin), "plan.set", Some(id), &detail).await
}

/// Close the months that ended: bill them, start the next, and move to the plan waiting for it. Safe to run often and
/// on several servers: a month has one bill, and only the server that moves the month on goes further.
pub async fn roll(tenants: &Tenants, today: &str) -> Result<usize> {
    let c = tenants.control();
    let due: Vec<String> =
        sqlx::query_scalar(&c.sql("SELECT id FROM tenants WHERE plan_id IS NOT NULL AND status IN ('active', 'paused') AND period_end <= ?"))
            .bind(today)
            .fetch_all(c.pool())
            .await?;
    let mut done = 0;
    for id in due {
        // One company's trouble (its database is down) leaves its month as it is, to try again, and not the others'.
        match roll_one(tenants, &id, today).await {
            Ok(n) => done += n,
            Err(e) => tracing::warn!(tenant = %id, error = %e, "its month is not closed yet"),
        }
    }
    Ok(done)
}

async fn roll_one(tenants: &Tenants, id: &str, today: &str) -> Result<usize> {
    let c = tenants.control();
    let mut done = 0;
    // A server that was off for months catches up month by month.
    for _ in 0..24 {
        let t = tenants.by_id(id).await?;
        let s = of(c, &t).await?;
        let (Some(plan), Some(from), Some(end)) = (s.plan, s.period_start, s.period_end) else { break };
        if end.as_str() > today {
            break;
        }
        // Ask its database first: once the month is moved on, a planned change would wait for the next one.
        let used = match &s.next {
            Some(_) => Some(usage(&tenants.db(&t).await?).await?),
            None => None,
        };
        let free = s.trial_until.as_deref().is_some_and(|u| end.as_str() <= u);
        if s.monthly > 0 && !free && t.status == "active" {
            let name = std::iter::once(plan.name.clone()).chain(s.addons.iter().map(addons::words)).collect::<Vec<_>>().join(" + ");
            bill(c, &t, &name, s.monthly, &from, &end).await?;
        }
        let moved = sqlx::query(&c.sql("UPDATE tenants SET period_start = ?, period_end = ? WHERE id = ? AND period_end = ?"))
            .bind(&end)
            .bind(next_month(&end))
            .bind(id)
            .bind(&end)
            .execute(c.pool())
            .await?;
        if moved.rows_affected() == 0 {
            break;
        }
        done += 1;
        addons::end_month(c, &t, &plan, &end).await?;
        if let Some(next) = s.next {
            let kept = addons::of(c, id).await?;
            let above = over(&used.unwrap_or_default(), &addons::raised(&next.limits, &kept));
            if above.is_empty() {
                apply(tenants, &t, &next).await?;
                audit(c, None, "plan.set", Some(id), &next.name).await?;
            } else {
                // It waits another month; super admin sees why.
                audit(c, None, "plan.waits", Some(id), &above.join("; ")).await?;
            }
        }
    }
    Ok(done)
}

async fn bill(c: &Db, t: &Tenant, name: &str, amount: i64, from: &str, end: &str) -> Result<()> {
    let n: i64 = sqlx::query_scalar(&c.sql("SELECT COUNT(*) FROM company_bills WHERE tenant_id = ?")).bind(&t.id).fetch_one(c.pool()).await?;
    let number = format!("CF-{}-{}{}-{:04}", t.slug.to_uppercase(), &from[..4], &from[5..7], n + 1);
    sqlx::query(&c.sql(
        "INSERT INTO company_bills (id, tenant_id, number, plan_name, period_start, period_end, amount, status, due_on, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, 'open', ?, ?) ON CONFLICT DO NOTHING",
    ))
    .bind(clinicflow_domain::new_id())
    .bind(&t.id)
    .bind(number)
    .bind(name)
    .bind(from)
    .bind(end)
    .bind(amount)
    .bind(add_days(end, DUE_DAYS))
    .bind(now_ms())
    .execute(c.pool())
    .await?;
    Ok(())
}

/// One company's bills, or everyone's; newest first.
pub async fn bills(c: &Db, tenant: Option<&str>) -> Result<Vec<Bill>> {
    let q = c.sql(&format!("{BILL} WHERE (? = '' OR b.tenant_id = ?) ORDER BY b.created_at DESC, b.number DESC LIMIT 200"));
    let id = tenant.unwrap_or("");
    Ok(sqlx::query_as(&q).bind(id).bind(id).fetch_all(c.pool()).await?)
}

pub async fn bill_by_id(c: &Db, id: &str) -> Result<Bill> {
    sqlx::query_as(&c.sql(&format!("{BILL} WHERE b.id = ?"))).bind(id).fetch_optional(c.pool()).await?.ok_or(StoreError::NotFound)
}

/// Bills with a payment link that may have been paid.
pub async fn asked(c: &Db) -> Result<Vec<Bill>> {
    Ok(sqlx::query_as(&format!("{BILL} WHERE b.status = 'open' AND b.link_id IS NOT NULL")).fetch_all(c.pool()).await?)
}

pub async fn keep_link(c: &Db, id: &str, link: Option<(&str, &str, i64)>) -> Result<()> {
    sqlx::query(&c.sql("UPDATE company_bills SET link_id = ?, link_url = ?, link_until = ? WHERE id = ?"))
        .bind(link.map(|l| l.0))
        .bind(link.map(|l| l.1))
        .bind(link.map(|l| l.2))
        .bind(id)
        .execute(c.pool())
        .await?;
    Ok(())
}

/// Paid or cancelled, once. `admin`: None when it was paid online.
pub async fn close_bill(c: &Db, id: &str, status: &str, reference: &str, admin: Option<&str>) -> Result<bool> {
    let b = bill_by_id(c, id).await?;
    let done = sqlx::query(&c.sql("UPDATE company_bills SET status = ?, paid_at = ?, reference = ? WHERE id = ? AND status = 'open'"))
        .bind(status)
        .bind((status == "paid").then(now_ms))
        .bind(reference.trim())
        .bind(id)
        .execute(c.pool())
        .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    audit(c, admin, if status == "paid" { "bill.paid" } else { "bill.cancelled" }, Some(&b.tenant_id), &format!("{} {}", b.number, reference.trim())).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::next_month;

    #[test]
    fn months() {
        assert_eq!(next_month("2026-12-24"), "2027-01-24");
        assert_eq!(next_month("2026-01-31"), "2026-02-28");
        assert_eq!(next_month("2026-02-28"), "2026-03-28");
    }
}
