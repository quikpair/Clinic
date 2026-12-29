//! The reports today's app never had: patients, bookings, diagnoses, lab, scans, batches, medicine profit, the H1
//! register, expenses, profit and loss, and what each staff member did.

use super::super::patients::age_on;
use super::super::stock;
use super::*;

/// What a patient's age falls in.
const AGES: [(&str, i64); 6] = [("Under 5", 4), ("5 to 17", 17), ("18 to 30", 30), ("31 to 45", 45), ("46 to 60", 60), ("Over 60", i64::MAX)];

struct Visitor {
    name: String,
    mrn: String,
    phone: Option<String>,
    gender: &'static str,
    age: Option<i64>,
    area: String,
    new: bool,
    visits: i64,
    last: String,
    billed: i64,
}

/// Everyone who visited, most recent first. New: registered in the period.
async fn visitors(db: &Db, p: &Period) -> Result<Vec<Visitor>> {
    type Row = (String, String, String, Option<String>, Option<String>, Option<String>, Option<String>, i64, i64, String);
    let rows: Vec<Row> = ask!(
        db,
        p,
        "SELECT p.id, p.full_name, p.mrn, p.phone_e164, p.gender, p.birth_date, p.address, p.created_at, v.n, v.last FROM patients p JOIN \
         (SELECT patient_id, CAST(COUNT(*) AS BIGINT) AS n, MAX(visit_date) AS last FROM encounters WHERE status <> 'cancelled' AND deleted_at IS NULL \
            AND visit_date >= ? AND visit_date <= ? AND (? IS NULL OR clinic_id = ?) GROUP BY patient_id) v ON v.patient_id = p.id ORDER BY v.last DESC, p.full_name",
        &p.from,
        &p.to
    );
    let billed: Vec<(String, i64)> = ask!(
        db,
        p,
        format!(
            "SELECT i.patient_id, CAST(SUM(i.total) AS BIGINT) FROM invoices i WHERE {BILLED} AND i.patient_id IS NOT NULL \
             AND i.visit_date >= ? AND i.visit_date <= ? AND (? IS NULL OR i.clinic_id = ?) GROUP BY i.patient_id"
        ),
        &p.from,
        &p.to
    );
    let billed: HashMap<String, i64> = billed.into_iter().collect();
    let start = p.ms().0;
    Ok(rows
        .into_iter()
        .map(|(id, name, mrn, phone, gender, birth, address, created, visits, last)| Visitor {
            name: shown_name(&name),
            mrn,
            phone,
            gender: match gender.as_deref() {
                Some("female") => "Female",
                Some("male") => "Male",
                Some("other") => "Other",
                _ => "Not known",
            },
            age: birth.and_then(|b| age_on(&b, &last)),
            area: area(address.as_deref()),
            new: created >= start,
            visits,
            last,
            billed: billed.get(&id).copied().unwrap_or_default(),
        })
        .collect())
}

/// The town on the address, else the district.
fn area(address: Option<&str>) -> String {
    let v: serde_json::Value = address.and_then(|a| serde_json::from_str(a).ok()).unwrap_or_default();
    ["city", "district"].iter().filter_map(|k| v[*k].as_str()).map(str::trim).find(|s| !s.is_empty()).unwrap_or_default().to_owned()
}

pub(super) async fn patients(db: &Db, p: &Period) -> Result<Table> {
    let rows = visitors(db, p)
        .await?
        .into_iter()
        .map(|v| {
            let kind = if v.new { "New" } else { "Returning" };
            vec![
                v.name.into(),
                v.mrn.into(),
                v.phone.into(),
                v.gender.to_string().into(),
                v.age.map(|a| a.to_string()).into(),
                v.area.into(),
                kind.to_string().into(),
                v.visits.into(),
                v.last.into(),
                v.billed.into(),
            ]
        })
        .collect();
    let columns = [
        ("Patient", Kind::Text),
        ("MRN", Kind::Text),
        ("Phone", Kind::Text),
        ("Gender", Kind::Text),
        ("Age", Kind::Text),
        ("Area", Kind::Text),
        ("New or returning", Kind::Text),
        ("Visits", Kind::Number),
        ("Last visit", Kind::Day),
        ("Billed", Kind::Money),
    ];
    Ok(Table::new(&columns, rows, "Everyone who visited in this period. New means registered in this period.").with_totals())
}

/// Patients and visits under some heading; those with no heading come last.
#[derive(Default)]
struct Count {
    patients: i64,
    new: i64,
    female: i64,
    male: i64,
    visits: i64,
    billed: i64,
}

impl Count {
    fn add(&mut self, v: &Visitor) {
        self.patients += 1;
        self.new += i64::from(v.new);
        self.female += i64::from(v.gender == "Female");
        self.male += i64::from(v.gender == "Male");
        self.visits += v.visits;
        self.billed += v.billed;
    }
}

pub(super) async fn groups(db: &Db, p: &Period) -> Result<Table> {
    let mut by: Vec<Count> = (0..=AGES.len()).map(|_| Count::default()).collect();
    for v in visitors(db, p).await? {
        let i = v.age.and_then(|a| AGES.iter().position(|g| a <= g.1)).unwrap_or(AGES.len());
        by[i].add(&v);
    }
    let rows = by
        .into_iter()
        .enumerate()
        .filter(|(_, c)| c.patients > 0)
        .map(|(i, c)| {
            let label = AGES.get(i).map_or("Age not known", |g| g.0);
            vec![
                label.to_string().into(),
                c.patients.into(),
                c.female.into(),
                c.male.into(),
                (c.patients - c.female - c.male).into(),
                c.new.into(),
                (c.patients - c.new).into(),
                c.visits.into(),
            ]
        })
        .collect();
    let columns = [
        ("Age", Kind::Text),
        ("Patients", Kind::Number),
        ("Female", Kind::Number),
        ("Male", Kind::Number),
        ("Other or not known", Kind::Number),
        ("New", Kind::Number),
        ("Returning", Kind::Number),
        ("Visits", Kind::Number),
    ];
    Ok(Table::new(&columns, rows, "Each patient is counted once, at their age on the last visit. New means registered in this period.").with_totals())
}

pub(super) async fn areas(db: &Db, p: &Period) -> Result<Table> {
    // "Kochi" and "kochi " are one place.
    let mut by: BTreeMap<String, (String, Count)> = BTreeMap::new();
    for v in visitors(db, p).await? {
        by.entry(v.area.to_lowercase()).or_insert_with(|| (v.area.clone(), Count::default())).1.add(&v);
    }
    let mut list: Vec<(String, Count)> = by.into_values().collect();
    list.sort_by_key(|(name, c)| (name.is_empty(), std::cmp::Reverse(c.patients)));
    let rows = list
        .into_iter()
        .map(|(name, c)| {
            let name = if name.is_empty() { "Not known".to_string() } else { name };
            vec![name.into(), c.patients.into(), c.new.into(), c.visits.into(), c.billed.into()]
        })
        .collect();
    let columns = [("Area", Kind::Text), ("Patients", Kind::Number), ("New", Kind::Number), ("Visits", Kind::Number), ("Billed", Kind::Money)];
    Ok(Table::new(&columns, rows, "Where patients come from: the town on their address, or the district when there is no town.").with_totals())
}

pub(super) async fn diagnoses(db: &Db, p: &Period) -> Result<Table> {
    let rows: Vec<(String, Option<String>, String)> = ask!(
        db,
        p,
        "SELECT c.text, c.code, c.patient_id FROM conditions c JOIN encounters e ON e.id = c.encounter_id \
         WHERE c.category = 'encounter-diagnosis' AND c.deleted_at IS NULL AND e.status <> 'cancelled' AND e.deleted_at IS NULL \
         AND e.visit_date >= ? AND e.visit_date <= ? AND (? IS NULL OR e.clinic_id = ?) ORDER BY e.visit_date, c.created_at",
        &p.from,
        &p.to
    );
    struct One {
        text: String,
        code: Option<String>,
        times: i64,
        patients: HashSet<String>,
    }
    let mut by: BTreeMap<String, One> = BTreeMap::new();
    for (text, code, patient) in rows {
        let text = text.trim().to_owned();
        let one = by.entry(text.to_lowercase()).or_insert_with(|| One { text, code: None, times: 0, patients: HashSet::new() });
        one.code = one.code.take().or(code.filter(|c| !c.is_empty()));
        one.times += 1;
        one.patients.insert(patient);
    }
    let mut list: Vec<One> = by.into_values().collect();
    list.sort_by_key(|o| std::cmp::Reverse((o.patients.len(), o.times)));
    let rows = list.into_iter().map(|o| vec![o.text.into(), o.code.into(), (o.patients.len() as i64).into(), o.times.into()]).collect();
    let columns = [("Diagnosis", Kind::Text), ("Code", Kind::Text), ("Patients", Kind::Number), ("Times", Kind::Number)];
    Ok(Table::new(&columns, rows, "What doctors wrote as the diagnosis of a visit. One patient can have more than one."))
}

pub(super) async fn bookings(db: &Db, p: &Period) -> Result<Table> {
    let rows: Vec<(String, Option<String>, String, String, i64)> = ask!(
        db,
        p,
        "SELECT a.practitioner_id, d.name, a.status, a.source, CAST(COUNT(*) AS BIGINT) FROM appointments a LEFT JOIN practitioners d ON d.id = a.practitioner_id \
         WHERE a.status <> 'pending_payment' AND a.deleted_at IS NULL AND a.starts_at >= ? AND a.starts_at <= ? AND (? IS NULL OR a.clinic_id = ?) \
         GROUP BY a.practitioner_id, d.name, a.status, a.source",
        format!("{}T00:00", p.from),
        format!("{}T23:59", p.to)
    );
    #[derive(Default)]
    struct One {
        booked: i64,
        came: i64,
        missed: i64,
        open: i64,
        cancelled: i64,
        moved: i64,
        online: i64,
    }
    let mut by: BTreeMap<(String, String), One> = BTreeMap::new();
    for (id, name, status, source, n) in rows {
        let o = by.entry((name.unwrap_or_else(|| "No doctor".into()), id)).or_default();
        match status.as_str() {
            "cancelled" => o.cancelled += n,
            // The new time is a booking of its own.
            "rescheduled" => {
                o.moved += n;
                continue;
            }
            "no_show" => o.missed += n,
            "booked" | "confirmed" => o.open += n,
            _ => o.came += n,
        }
        o.booked += n;
        o.online += if matches!(source.as_str(), "public_web" | "patient_portal" | "whatsapp" | "api") { n } else { 0 };
    }
    let rows = by
        .into_iter()
        .map(|((name, _), o)| {
            vec![
                name.into(),
                o.booked.into(),
                o.came.into(),
                o.missed.into(),
                o.open.into(),
                o.cancelled.into(),
                percent(o.cancelled, o.booked).into(),
                o.moved.into(),
                o.online.into(),
            ]
        })
        .collect();
    let columns = [
        ("Doctor", Kind::Text),
        ("Booked", Kind::Number),
        ("Came", Kind::Number),
        ("Did not come", Kind::Number),
        ("Not checked in", Kind::Number),
        ("Cancelled", Kind::Number),
        ("Cancelled of all", Kind::Percent),
        ("Moved to another time", Kind::Number),
        ("Booked by the patient", Kind::Number),
    ];
    let note = "By the day of the booking. A booking moved to another time counts once, at its new time. \
                Booked by the patient is from the booking page, the patient app and WhatsApp.";
    Ok(Table::new(&columns, rows, note).with_totals())
}

/// Hours for a report to be ready, as minutes.
fn took(from: Option<i64>, to: Option<i64>) -> Option<i64> {
    let ms = to? - from?;
    (ms >= 0).then_some(ms / 60_000)
}

pub(super) async fn lab(db: &Db, p: &Period) -> Result<Table> {
    let (a, b) = p.ms();
    type Row = (String, String, i64, i64, Option<i64>, i64);
    let rows: Vec<Row> = ask!(
        db,
        p,
        "SELECT i.lab_test_id, i.display, i.price, o.registered_at, (SELECT MIN(r.released_at) FROM lab_reports r WHERE r.lab_order_id = o.id AND r.deleted_at IS NULL), \
           CAST((SELECT COUNT(*) FROM lab_results x WHERE x.lab_order_item_id = i.id AND x.deleted_at IS NULL AND x.flag IS NOT NULL AND x.flag NOT IN ('', 'N')) AS BIGINT) \
         FROM lab_order_items i JOIN lab_orders o ON o.id = i.lab_order_id WHERE i.status <> 'cancelled' AND o.status <> 'cancelled' AND i.deleted_at IS NULL AND o.deleted_at IS NULL \
         AND o.registered_at >= ? AND o.registered_at < ? AND (? IS NULL OR o.clinic_id = ?) ORDER BY o.registered_at",
        a,
        b
    );
    #[derive(Default)]
    struct One {
        name: String,
        done: i64,
        reported: i64,
        abnormal: i64,
        times: Vec<i64>,
        amount: i64,
    }
    let mut by: HashMap<String, One> = HashMap::new();
    for (test, name, price, registered, released, odd) in rows {
        let o = by.entry(test).or_default();
        o.name = name;
        o.done += 1;
        o.reported += i64::from(released.is_some());
        o.abnormal += i64::from(odd > 0);
        o.times.extend(took(Some(registered), released));
        o.amount += price;
    }
    let mut list: Vec<One> = by.into_values().collect();
    list.sort_by(|a, b| b.done.cmp(&a.done).then(a.name.cmp(&b.name)));
    let rows =
        list.into_iter().map(|o| vec![o.name.into(), o.done.into(), o.reported.into(), o.abnormal.into(), median(o.times).into(), o.amount.into()]).collect();
    let columns = [
        ("Test", Kind::Text),
        ("Tests", Kind::Number),
        ("Reported", Kind::Number),
        ("With an abnormal result", Kind::Number),
        ("Usual time to the report", Kind::Minutes),
        ("Price", Kind::Money),
    ];
    Ok(Table::new(&columns, rows, "By the day the test was registered. Price is the list price, before any discount.").with_totals())
}

pub(super) async fn scans(db: &Db, p: &Period) -> Result<Table> {
    let (a, b) = p.ms();
    type Row = (String, String, String, String, Option<i64>, Option<i64>);
    let rows: Vec<Row> = ask!(
        db,
        p,
        "SELECT s.id, s.name, s.modality, e.status, e.done_at, \
           (SELECT MIN(r.signed_at) FROM scan_reports r WHERE r.scan_exam_id = e.id AND r.status <> 'draft' AND r.deleted_at IS NULL) \
         FROM scan_exams e JOIN scan_orders o ON o.id = e.scan_order_id JOIN radiology_services s ON s.id = e.radiology_service_id \
         WHERE e.status <> 'cancelled' AND e.deleted_at IS NULL AND o.deleted_at IS NULL AND o.created_at >= ? AND o.created_at < ? AND (? IS NULL OR o.clinic_id = ?)",
        a,
        b
    );
    #[derive(Default)]
    struct One {
        name: String,
        modality: String,
        asked: i64,
        done: i64,
        reported: i64,
        times: Vec<i64>,
    }
    let mut by: HashMap<String, One> = HashMap::new();
    for (id, name, modality, status, done, signed) in rows {
        let o = by.entry(id).or_default();
        (o.name, o.modality) = (name, modality);
        o.asked += 1;
        o.done += i64::from(matches!(status.as_str(), "done" | "reported"));
        o.reported += i64::from(signed.is_some());
        o.times.extend(took(done, signed));
    }
    let mut list: Vec<One> = by.into_values().collect();
    list.sort_by(|a, b| b.asked.cmp(&a.asked).then(a.name.cmp(&b.name)));
    let kind = |m: &str| match m {
        "xray" => "X-ray".to_owned(),
        "ultrasound" => "Ultrasound".to_owned(),
        "ct" | "mri" | "ecg" => m.to_uppercase(),
        other => {
            let mut c = other.replace('_', " ").chars().collect::<Vec<_>>();
            if let Some(f) = c.first_mut() {
                f.make_ascii_uppercase();
            }
            c.into_iter().collect()
        }
    };
    let rows = list
        .into_iter()
        .map(|o| {
            let kind = kind(&o.modality);
            vec![o.name.into(), kind.into(), o.asked.into(), o.done.into(), o.reported.into(), median(o.times).into()]
        })
        .collect();
    let columns = [
        ("Scan", Kind::Text),
        ("Type", Kind::Text),
        ("Asked for", Kind::Number),
        ("Done", Kind::Number),
        ("Reported", Kind::Number),
        ("Usual time to the report", Kind::Minutes),
    ];
    Ok(Table::new(&columns, rows, "By the day the scan was asked for. The time is from the scan to the signed report.").with_totals())
}

/// What is in the store at this moment, whatever the dates chosen.
pub(super) async fn batches(db: &Db, p: &Period) -> Result<Table> {
    type Row = (String, String, String, Option<String>, i64, i64, i64, i64);
    let rows: Vec<Row> = sqlx::query_as(&db.sql(
        "SELECT m.name, b.batch_no, b.expiry_date, v.name, CAST(SUM(s.qty_available + s.qty_reserved) AS BIGINT), CAST(SUM(s.qty_damaged + s.qty_quarantine) AS BIGINT), b.purchase_price, b.mrp \
         FROM stock s JOIN stock_batches b ON b.id = s.batch_id JOIN medicines m ON m.id = s.medicine_id JOIN inventory_locations o ON o.id = s.location_id \
         JOIN warehouses w ON w.id = o.warehouse_id LEFT JOIN suppliers v ON v.id = b.supplier_id WHERE s.deleted_at IS NULL AND (? IS NULL OR w.clinic_id = ?) \
         GROUP BY b.id, m.name, b.batch_no, b.expiry_date, v.name, b.purchase_price, b.mrp \
         HAVING SUM(s.qty_available + s.qty_reserved + s.qty_damaged + s.qty_quarantine) > 0 ORDER BY b.expiry_date, m.name, b.batch_no",
    ))
    .bind(&p.clinic)
    .bind(&p.clinic)
    .fetch_all(db.pool())
    .await?;
    let day = today();
    let rows = rows
        .into_iter()
        .map(|(name, batch, expiry, supplier, units, aside, cost, mrp)| {
            let state = match days_between(&day, &expiry) {
                Some(d) if d <= 0 => "Expired",
                Some(d) if d <= 30 => "In 30 days",
                Some(d) if d <= 90 => "In 90 days",
                _ => "",
            };
            vec![
                name.into(),
                batch.into(),
                expiry.into(),
                state.to_string().into(),
                units.into(),
                aside.into(),
                ((units + aside) * cost).into(),
                (units * mrp).into(),
                supplier.into(),
            ]
        })
        .collect();
    let columns = [
        ("Medicine", Kind::Text),
        ("Batch", Kind::Text),
        ("Expiry", Kind::Day),
        ("Expires", Kind::Text),
        ("Units", Kind::Number),
        ("Set aside", Kind::Number),
        ("Value at cost", Kind::Money),
        ("Value at MRP", Kind::Money),
        ("Supplier", Kind::Text),
    ];
    Ok(Table::new(&columns, rows, "What is in stock now, whatever dates are chosen. The first to expire is at the top.").with_totals())
}

pub(super) async fn reorder(db: &Db, p: &Period) -> Result<Table> {
    let all = clinics(db, &p.clinic.clone().map(|c| vec![c])).await?.clinics;
    let mut rows = vec![];
    for c in all {
        for r in stock::shelf(db, &c.id, "", "low").await?.rows {
            rows.push(vec![c.name.clone().into(), r.name.into(), r.on_shelf.into(), r.reorder_level.into(), r.refill_to.map(|n| n.to_string()).into()]);
        }
    }
    let columns =
        [("Clinic", Kind::Text), ("Medicine", Kind::Text), ("On shelf now", Kind::Number), ("Reorder level", Kind::Number), ("Fill up to", Kind::Text)];
    Ok(Table::new(&columns, rows, "Medicines at or under their reorder level now, whatever dates are chosen."))
}

pub(super) async fn medicine_profit(db: &Db, p: &Period) -> Result<Table> {
    let rows: Vec<(String, i64, i64, i64, i64)> = ask!(
        db,
        p,
        format!(
            "SELECT m.name, CAST(SUM(l.quantity) AS BIGINT), CAST(SUM(l.total - l.tax_amount) AS BIGINT), CAST(SUM(l.quantity * COALESCE(b.purchase_price, 0)) AS BIGINT), \
               CAST(SUM(CASE WHEN b.id IS NULL THEN 1 ELSE 0 END) AS BIGINT) \
             FROM invoice_items l JOIN invoices i ON i.id = l.invoice_id JOIN medicines m ON m.id = l.medicine_id LEFT JOIN stock_batches b ON b.id = l.batch_id \
             WHERE {BILLED} AND l.deleted_at IS NULL AND i.visit_date >= ? AND i.visit_date <= ? AND (? IS NULL OR i.clinic_id = ?) GROUP BY m.id, m.name"
        ),
        &p.from,
        &p.to
    );
    let unknown: i64 = rows.iter().map(|r| r.4).sum();
    let (sold, cost) = rows.iter().fold((0, 0), |(s, c), r| (s + r.2, c + r.3));
    let mut rows: Vec<_> = rows.into_iter().map(|(name, units, sold, cost, _)| (name, units, sold, cost, sold - cost)).collect();
    rows.sort_by(|a, b| b.4.cmp(&a.4).then(a.0.cmp(&b.0)));
    let rows = rows
        .into_iter()
        .map(|(name, units, sold, cost, profit)| vec![name.into(), units.into(), sold.into(), cost.into(), profit.into(), percent(profit, sold).into()])
        .collect();
    let columns = [
        ("Medicine", Kind::Text),
        ("Units sold", Kind::Number),
        ("Sold for, before GST", Kind::Money),
        ("Cost", Kind::Money),
        ("Profit", Kind::Money),
        ("Profit of sales", Kind::Percent),
    ];
    let mut note =
        "Bill amounts after discount, less what the batch cost. Returns are taken off. Expired and damaged medicines are in Stock corrections.".to_string();
    if unknown > 0 {
        note.push_str(&format!(" {unknown} bill lines have no batch, so their cost is not known and is counted as zero."));
    }
    let mut t = Table::new(&columns, rows, &note).with_totals();
    if let Some(last) = t.totals.last_mut() {
        *last = percent(sold - cost, sold).into();
    }
    Ok(t)
}

/// The register of Schedule H1 and X sales.
pub(super) async fn h1(db: &Db, p: &Period) -> Result<Table> {
    let (a, b) = p.ms();
    type Row = (i64, String, Option<String>, Option<String>, Option<String>, Option<String>, String, String, String, i64, i64, Option<String>);
    let rows: Vec<Row> = ask!(
        db,
        p,
        "SELECT s.created_at, s.sale_no, COALESCE(p.full_name, s.customer_name), COALESCE(p.phone_e164, s.customer_phone), p.address, COALESCE(d.name, s.prescriber_name), \
           m.name, m.schedule, b.batch_no, i.quantity, i.returned_quantity, u.name \
         FROM sale_items i JOIN sales s ON s.id = i.sale_id JOIN medicines m ON m.id = i.medicine_id JOIN stock_batches b ON b.id = i.batch_id LEFT JOIN patients p ON p.id = s.patient_id \
         LEFT JOIN prescriptions x ON x.id = s.prescription_id LEFT JOIN practitioners d ON d.id = x.practitioner_id LEFT JOIN users u ON u.id = s.sold_by \
         WHERE m.schedule IN ('h1', 'x') AND i.deleted_at IS NULL AND s.deleted_at IS NULL AND s.status NOT IN ('void', 'cancelled') \
         AND s.created_at >= ? AND s.created_at < ? AND (? IS NULL OR s.clinic_id = ?) ORDER BY s.created_at, s.sale_no, m.name",
        a,
        b
    );
    let rows = rows
        .into_iter()
        .map(|(at, sale, who, phone, address, doctor, name, schedule, batch, units, back, by)| {
            vec![
                day_of(at).into(),
                sale.into(),
                who.map(|w| shown_name(&w)).into(),
                phone.into(),
                area(address.as_deref()).into(),
                doctor.into(),
                name.into(),
                schedule.to_uppercase().into(),
                batch.into(),
                units.into(),
                back.into(),
                by.into(),
            ]
        })
        .collect();
    let columns = [
        ("Day", Kind::Day),
        ("Sale", Kind::Text),
        ("Patient", Kind::Text),
        ("Phone", Kind::Text),
        ("Area", Kind::Text),
        ("Doctor", Kind::Text),
        ("Medicine", Kind::Text),
        ("Schedule", Kind::Text),
        ("Batch", Kind::Text),
        ("Units", Kind::Number),
        ("Brought back", Kind::Number),
        ("Sold by", Kind::Text),
    ];
    Ok(Table::new(&columns, rows, "Every sale of a Schedule H1 or Schedule X medicine, oldest first."))
}

/// Money paid out by hand (not moved between the clinic's own accounts). Accounts are the company's, not a clinic's.
async fn paid_by_hand(db: &Db, p: &Period) -> Result<Vec<(i64, i64, Option<String>, Option<String>)>> {
    if p.clinic.is_some() {
        return Ok(vec![]);
    }
    let (a, b) = p.ms();
    Ok(sqlx::query_as(&db.sql(
        "SELECT m.moved_at, m.amount, COALESCE(m.note, m.reference), u.name FROM account_moves m LEFT JOIN users u ON u.id = m.moved_by \
         WHERE m.from_account_id IS NOT NULL AND m.to_account_id IS NULL AND m.cancelled_at IS NULL AND m.deleted_at IS NULL AND m.moved_at >= ? AND m.moved_at < ?",
    ))
    .bind(a)
    .bind(b)
    .fetch_all(db.pool())
    .await?)
}

pub(super) async fn expenses(db: &Db, p: &Period) -> Result<Table> {
    let (a, b) = p.ms();
    /// when, kind, amount, what for, by whom
    type Spent = (i64, String, i64, Option<String>, Option<String>);
    type Written = (i64, String, i64, Option<String>, Option<String>, String, Option<String>);
    let written: Vec<Written> = ask!(
        db,
        p,
        "SELECT e.spent_at, e.category, e.amount, e.note, u.name, e.source, e.paid_to FROM expenses e LEFT JOIN users u ON u.id = e.spent_by \
         WHERE e.deleted_at IS NULL AND e.status = 'paid' AND e.spent_at >= ? AND e.spent_at < ? AND (? IS NULL OR e.clinic_id = ?)",
        a,
        b
    );
    let mut list: Vec<(Spent, &str)> = written
        .into_iter()
        .map(|(at, kind, n, note, by, source, to)| {
            let why = [to, note].into_iter().flatten().collect::<Vec<_>>().join(", ");
            ((at, kind, n, (!why.is_empty()).then_some(why), by), if source == "drawer" { "Petty cash" } else { "Expenses" })
        })
        .collect();
    list.extend(paid_by_hand(db, p).await?.into_iter().map(|(at, amount, note, by)| ((at, "Other".to_string(), amount, note, by), "From an account")));
    list.sort_by_key(|r| std::cmp::Reverse(r.0.0));
    let mut kinds: BTreeMap<String, i64> = BTreeMap::new();
    for r in &list {
        *kinds.entry(r.0.1.clone()).or_default() += r.0.2;
    }
    let mut kinds: Vec<(String, i64)> = kinds.into_iter().collect();
    kinds.sort_by_key(|k| std::cmp::Reverse(k.1));
    let kinds: Vec<String> = kinds.iter().map(|(k, n)| format!("{k} {}", Paise(*n))).collect();
    let mut note = if kinds.is_empty() { String::new() } else { format!("By kind: {}. ", kinds.join(", ")) };
    note.push_str("Petty cash and paid expenses");
    note.push_str(match p.clinic {
        Some(_) => " of this clinic. Money paid out of the bank and other accounts is only in All clinics.",
        None => ", and money paid out of an account by hand. Payments to suppliers and doctors are in Profit and loss.",
    });
    let rows = list
        .into_iter()
        .map(|((at, kind, n, why, by), from)| vec![day_of(at).into(), kind.into(), why.into(), n.into(), from.to_string().into(), by.into()])
        .collect();
    let columns = [("Day", Kind::Day), ("Kind", Kind::Text), ("What for", Kind::Text), ("Amount", Kind::Money), ("Paid from", Kind::Text), ("By", Kind::Text)];
    Ok(Table::new(&columns, rows, &note).with_totals())
}

/// Money in and out by the month it moved (doc 14): a column for each month, the lines underneath each other.
pub(super) async fn profit(db: &Db, p: &Period) -> Result<Table> {
    const LINES: [&str; 7] = [
        "Received from patients",
        "Given back to patients",
        "Card and online charges",
        "Paid to suppliers",
        "Paid to doctors",
        "Expenses and petty cash",
        "Other money paid out",
    ];
    let (a, b) = p.ms();
    let mut moved: Vec<(usize, i64, i64)> = vec![];
    let own = "deleted_at IS NULL AND";
    let by_clinic = [
        (0, "paid_at", "amount", format!("payments WHERE status = 'completed' AND {own}")),
        (1, "refunded_at", "-amount", format!("refunds WHERE {own}")),
        (2, "paid_at", "-charge_amount", format!("payments WHERE status = 'completed' AND {own}")),
        (4, "paid_at", "-amount", format!("payouts WHERE {own}")),
        (5, "spent_at", "-amount", format!("expenses WHERE status = 'paid' AND {own}")),
    ];
    for (line, at, amount, rest) in by_clinic {
        let rows: Vec<(i64, i64)> = ask!(db, p, format!("SELECT {at}, {amount} FROM {rest} {at} >= ? AND {at} < ? AND (? IS NULL OR clinic_id = ?)"), a, b);
        moved.extend(rows.into_iter().map(|(at, n)| (line, at, n)));
    }
    if p.clinic.is_none() {
        // A payment to a supplier is kept as less than zero: what is owed goes down.
        let q = db
            .sql("SELECT created_at, amount FROM supplier_ledger_entries WHERE kind = 'payment' AND deleted_at IS NULL AND created_at >= ? AND created_at < ?");
        let paid: Vec<(i64, i64)> = sqlx::query_as(&q).bind(a).bind(b).fetch_all(db.pool()).await?;
        moved.extend(paid.into_iter().map(|(at, n)| (3, at, n)));
        moved.extend(paid_by_hand(db, p).await?.into_iter().map(|(at, n, ..)| (6, at, -n)));
    }
    let mut months: Vec<String> = vec![];
    let mut day = format!("{}-01", &p.from[..7]);
    while day <= p.to && months.len() < 13 {
        months.push(day[..7].to_owned());
        // The first of the next month.
        day = add_days(&day, 31).map(|d| format!("{}-01", &d[..7])).unwrap_or_default();
        if day.is_empty() {
            break;
        }
    }
    let mut sums = vec![vec![0_i64; months.len()]; LINES.len()];
    for (line, at, n) in moved {
        if let Some(m) = months.iter().position(|m| day_of(at).starts_with(m.as_str())) {
            sums[line][m] += n;
        }
    }
    // One clinic has no lines for what the company pays.
    let shown = |line: usize| p.clinic.is_none() || !matches!(line, 3 | 6);
    let names: Vec<String> = months.iter().map(|m| month_name(m)).collect();
    let mut columns = vec![("", Kind::Text)];
    columns.extend(names.iter().map(|n| (n.as_str(), Kind::Money)));
    if months.len() > 1 {
        columns.push(("Total", Kind::Money));
    }
    let line = |name: &str, by: Vec<i64>| {
        let mut row: Vec<Cell> = vec![name.to_string().into()];
        let sum: i64 = by.iter().sum();
        row.extend(by.into_iter().map(Cell::from));
        if months.len() > 1 {
            row.push(sum.into());
        }
        row
    };
    let rows = LINES.iter().enumerate().filter(|(i, _)| shown(*i)).map(|(i, name)| line(name, sums[i].clone())).collect();
    let note = match p.clinic {
        None => {
            "By the day money was received or paid, not billed. Other money paid out is what was taken out of an account by hand, \
             also anything the owner took out. Money put into an account by hand is not counted. Medicines in stock are not counted."
        }
        Some(_) => {
            "By the day money was received or paid, not billed. For one clinic only: payments to suppliers, and money taken out of an account by hand, \
             are kept for all clinics together, so they are not taken off here. Someone who sees all clinics gets the full profit."
        }
    };
    let mut t = Table::new(&columns, rows, note);
    let left = (0..months.len()).map(|m| sums.iter().map(|s| s[m]).sum()).collect();
    t.totals = line(if p.clinic.is_none() { "Profit or loss" } else { "Left, before suppliers and rent" }, left);
    Ok(t)
}

/// `2026-03` as "Mar 2026".
fn month_name(m: &str) -> String {
    const NAMES: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let n: usize = m[5..].parse().unwrap_or(1);
    format!("{} {}", NAMES[(n - 1).min(11)], &m[..4])
}

/// What each person did, from who is written on the record.
pub(super) async fn work(db: &Db, p: &Period) -> Result<Table> {
    let (a, b) = p.ms();
    // who, when, clinic, how much, from where
    let counted = [
        ("created_by", "created_at", "registered_clinic_id", "COUNT(*)", "patients WHERE merged_into_id IS NULL"),
        ("booked_by_user_id", "created_at", "clinic_id", "COUNT(*)", "appointments WHERE status <> 'rescheduled'"),
        ("created_by", "created_at", "clinic_id", "COUNT(*)", "encounters WHERE status <> 'cancelled'"),
        ("created_by", "created_at", "clinic_id", "COUNT(*)", "invoices WHERE status NOT IN ('draft', 'void')"),
        ("collected_by_user_id", "paid_at", "clinic_id", "SUM(amount)", "payments WHERE status = 'completed'"),
        ("refunded_by", "refunded_at", "clinic_id", "SUM(-amount)", "refunds WHERE 1 = 1"),
    ];
    let mut by: HashMap<String, [i64; 6]> = HashMap::new();
    for (i, (who, at, clinic, what, from)) in counted.into_iter().enumerate() {
        let rows: Vec<(String, i64)> = ask!(
            db,
            p,
            format!(
                "SELECT {who}, CAST({what} AS BIGINT) FROM {from} AND {who} IS NOT NULL AND deleted_at IS NULL AND {at} >= ? AND {at} < ? AND (? IS NULL OR {clinic} = ?) GROUP BY {who}"
            ),
            a,
            b
        );
        for (who, n) in rows {
            by.entry(who).or_default()[i] = n;
        }
    }
    let people: Vec<(String, String)> = sqlx::query_as("SELECT id, name FROM users ORDER BY name").fetch_all(db.pool()).await?;
    let rows = people
        .into_iter()
        .filter_map(|(id, name)| {
            let [patients, bookings, visits, bills, paid, back] = by.remove(&id)?;
            Some(vec![name.into(), patients.into(), bookings.into(), visits.into(), bills.into(), (paid + back).into()])
        })
        .collect();
    let columns = [
        ("Name", Kind::Text),
        ("Patients registered", Kind::Number),
        ("Bookings made", Kind::Number),
        ("Patients checked in", Kind::Number),
        ("Bills made", Kind::Number),
        ("Collected, less refunds", Kind::Money),
    ];
    Ok(Table::new(&columns, rows, "Only what staff did themselves: online bookings and payments have nobody's name. Doctors' visits are in Doctors.")
        .with_totals())
}
