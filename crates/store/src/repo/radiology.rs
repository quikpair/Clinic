//! Radiology (port step 6b; mock-up docs/mockups/radiology.html; today's docs/radiology.md):
//! order → book a room and time → scan → report → sign. Doctor orders come from Complete in the consultation (billed
//! with the visit); the scan desk registers walk-ins and outside referrals (billed at the desk). Times are UTC ms;
//! the department's day runs 08:00–20:00 India time.

use super::billing::{self, CounterBill, ExtraLine, InvoiceOut, PaymentIn};
use super::encounters::{self, ChargeIn};
use super::lab::{V, day_start_ms, insert, referrer, update};
use super::notifications::{self, New, To};
use super::reminders::local;
use crate::{Db, Result, StoreError, Tx, now_ms, today};
use clinicflow_domain::numbering;
use clinicflow_domain::roles::Role;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

fn new_id() -> String {
    clinicflow_domain::new_id()
}

const IST: i64 = 19_800_000;
const MINUTE: i64 = 60_000;
const DAY_OPENS: i64 = 8 * 60;
const DAY_CLOSES: i64 = 20 * 60;

/// Midnight (India time) of a `YYYY-MM-DD` day, in UTC ms.
fn midnight(day: &str) -> Result<i64> {
    let days = clinicflow_domain::lab::days_between("1970-01-01", day).ok_or_else(|| StoreError::Invalid("Pick a day".into()))?;
    Ok(days * 86_400_000 - IST)
}

// ---------------------------------------------------------------- catalog and rooms

/// A scan in the catalog, with its price from the billing service.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Scan {
    pub id: String,
    pub service_id: Option<String>,
    pub code: String,
    pub name: String,
    pub modality: String,
    pub body_site: Option<String>,
    pub duration_minutes: i64,
    pub contrast: i64,
    pub preparation: Option<String>,
    #[serde(skip)]
    pub report_template: Option<String>,
    pub is_active: i64,
    pub price: Option<i64>,
}

const SCAN_COLS: &str = "r.id, r.service_id, r.code, r.name, r.modality, r.body_site, r.duration_minutes, r.contrast, r.preparation, r.report_template, r.is_active, \
    s.default_price AS price FROM radiology_services r LEFT JOIN services s ON s.id = r.service_id";

pub async fn catalog(db: &Db) -> Result<Vec<Scan>> {
    provision(db).await?;
    Ok(sqlx::query_as(&format!("SELECT {SCAN_COLS} WHERE r.is_active = 1 AND r.deleted_at IS NULL ORDER BY r.sort")).fetch_all(db.pool()).await?)
}

/// Every scan, also those not in use, for the list's editor.
pub(crate) async fn all_scans(db: &Db) -> Result<Vec<Scan>> {
    provision(db).await?;
    Ok(sqlx::query_as(&format!("SELECT {SCAN_COLS} WHERE r.deleted_at IS NULL ORDER BY r.sort")).fetch_all(db.pool()).await?)
}

pub(crate) async fn scan_by_id(tx: &mut Tx, id: &str) -> Result<Scan> {
    sqlx::query_as(&tx.sql(&format!("SELECT {SCAN_COLS} WHERE r.id = ? AND r.deleted_at IS NULL")))
        .bind(id)
        .fetch_optional(&mut *tx.tx)
        .await?
        .ok_or_else(|| StoreError::Invalid("Unknown scan".into()))
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Room {
    pub id: String,
    pub clinic_id: String,
    pub name: String,
    /// Comma list: xray,mammography.
    pub modalities: String,
}

pub async fn rooms(db: &Db) -> Result<Vec<Room>> {
    provision(db).await?;
    Ok(sqlx::query_as("SELECT id, clinic_id, name, modalities FROM scan_rooms WHERE deleted_at IS NULL ORDER BY clinic_id, sort").fetch_all(db.pool()).await?)
}

type ScanSeed = (&'static str, &'static str, &'static str, &'static str, i64, i64, bool, Option<&'static str>, &'static str);

/// Today's starter catalog (RadiologyDefaults): code, name, modality, body part, minutes, price (rupees), contrast,
/// preparation, report template. Departments review the templates and preparation before use.
fn seeds() -> Vec<ScanSeed> {
    let fasting = "Fast for 6 hours before the scan. Usual medicines can be taken with a little water.";
    let full_bladder = "Drink 4–5 glasses of water one hour before the scan and do not pass urine until the scan is done.";
    let metal = "Remove jewellery and metal objects. Tell the staff about any pacemaker, implant or pregnancy.";
    let contrast = "Fast for 4 hours. Bring recent kidney function (creatinine) results. Tell the staff about allergies, diabetes medicines or pregnancy.";
    let abd: &'static str = Box::leak(format!("{fasting} {full_bladder}").into_boxed_str());
    vec![
        (
            "XR-CHEST",
            "X-ray chest PA view",
            "xray",
            "Chest",
            10,
            350,
            false,
            Some(metal),
            "Trachea is central.\nBoth lung fields are clear.\nCostophrenic angles are clear.\nCardiac size and shape are within normal limits.\nBoth hila are normal.\nBony thorax is normal.",
        ),
        (
            "XR-KUB",
            "X-ray KUB",
            "xray",
            "Abdomen",
            10,
            350,
            false,
            None,
            "No radio-opaque calculus is seen in the region of the kidneys, ureters or bladder.\nBowel gas pattern is normal.\nPsoas shadows are normal.\nVisualised bones are normal.",
        ),
        (
            "XR-LSS",
            "X-ray lumbosacral spine AP & lateral",
            "xray",
            "Lumbar spine",
            15,
            500,
            false,
            None,
            "Lumbar lordosis is maintained.\nVertebral body heights are maintained.\nIntervertebral disc spaces are preserved.\nPedicles and posterior elements are normal.\nNo spondylolisthesis.",
        ),
        (
            "XR-KNEE",
            "X-ray knee AP & lateral",
            "xray",
            "Knee",
            10,
            450,
            false,
            None,
            "Joint space is preserved.\nNo fracture or dislocation.\nNo osteophytes.\nSoft tissues are normal.",
        ),
        (
            "XR-PNS",
            "X-ray paranasal sinuses (Waters view)",
            "xray",
            "Sinuses",
            10,
            350,
            false,
            None,
            "Maxillary, frontal and ethmoid sinuses are clear.\nNasal septum is central.\nNo bony erosion.",
        ),
        (
            "US-ABD",
            "Ultrasound whole abdomen",
            "ultrasound",
            "Abdomen",
            20,
            1200,
            false,
            Some(abd),
            "Liver: normal in size and echotexture. No focal lesion. Intrahepatic biliary radicles are not dilated.\nGallbladder: well distended. No calculus. Wall thickness normal.\nCBD: normal calibre.\nPancreas: normal in size and echotexture.\nSpleen: normal in size and echotexture.\nKidneys: both normal in size, shape and position. Corticomedullary differentiation maintained. No calculus or hydronephrosis.\nUrinary bladder: well distended. Wall normal. No calculus.\nNo free fluid in the abdomen.",
        ),
        (
            "US-PELVIS",
            "Ultrasound pelvis",
            "ultrasound",
            "Pelvis",
            20,
            1000,
            false,
            Some(full_bladder),
            "Urinary bladder: well distended. Wall normal.\nUterus: normal in size and echotexture. Endometrial thickness: __ mm.\nOvaries: both normal in size and appearance.\nNo adnexal mass. No free fluid in the pouch of Douglas.",
        ),
        (
            "US-KUB",
            "Ultrasound KUB",
            "ultrasound",
            "Kidneys, ureters, bladder",
            15,
            900,
            false,
            Some(full_bladder),
            "Right kidney: __ × __ cm. Normal echotexture. No calculus or hydronephrosis.\nLeft kidney: __ × __ cm. Normal echotexture. No calculus or hydronephrosis.\nUreters: not dilated.\nUrinary bladder: well distended. Wall normal. No calculus.\nPost-void residual volume: __ mL.",
        ),
        (
            "US-OBS",
            "Ultrasound obstetric (growth scan)",
            "ultrasound",
            "Obstetric",
            25,
            1200,
            false,
            None,
            "Single live intrauterine fetus.\nPresentation: __. Fetal heart rate: __ bpm.\nBPD __ mm, HC __ mm, AC __ mm, FL __ mm.\nEstimated fetal weight: __ g. Gestational age by biometry: __ weeks __ days.\nPlacenta: __, grade __. Liquor: adequate (AFI __ cm).",
        ),
        (
            "US-THYROID",
            "Ultrasound thyroid",
            "ultrasound",
            "Neck",
            15,
            900,
            false,
            None,
            "Right lobe: __ × __ × __ cm. Normal echotexture.\nLeft lobe: __ × __ × __ cm. Normal echotexture.\nIsthmus: __ mm.\nNo focal nodule. No cervical lymphadenopathy.",
        ),
        (
            "CT-BRAIN",
            "CT brain (plain)",
            "ct",
            "Head",
            15,
            2500,
            false,
            Some(metal),
            "No intra-axial or extra-axial haemorrhage.\nGrey–white matter differentiation is maintained.\nVentricles and sulci are normal for age.\nNo midline shift or mass effect.\nPosterior fossa structures are normal.\nVisualised bones and paranasal sinuses are normal.",
        ),
        (
            "CT-ABD-C",
            "CT abdomen & pelvis (contrast)",
            "ct",
            "Abdomen & pelvis",
            30,
            6500,
            true,
            Some(contrast),
            "Liver, gallbladder, pancreas, spleen and adrenals are normal.\nBoth kidneys enhance and excrete contrast normally. No hydronephrosis.\nBowel loops are normal.\nNo lymphadenopathy. No free fluid.\nUrinary bladder and pelvic organs are normal.\nVisualised bones are normal.",
        ),
        (
            "MR-BRAIN",
            "MRI brain (plain)",
            "mri",
            "Head",
            30,
            6000,
            false,
            Some(metal),
            "No signal abnormality in the brain parenchyma.\nNo restricted diffusion.\nVentricles and sulci are normal for age.\nNo mass, haemorrhage or midline shift.\nPituitary, orbits and posterior fossa are normal.",
        ),
        (
            "MR-LSS",
            "MRI lumbosacral spine",
            "mri",
            "Lumbar spine",
            30,
            6000,
            false,
            Some(metal),
            "Lumbar lordosis is maintained.\nVertebral body heights and marrow signal are normal.\nIntervertebral discs: __.\nSpinal canal and neural foramina: __.\nConus medullaris ends at __ and is normal in signal.",
        ),
        (
            "MAMMO",
            "Mammography (both breasts)",
            "mammography",
            "Breasts",
            20,
            1800,
            false,
            Some("Do not use deodorant, powder or lotion on the chest or underarms on the day of the scan."),
            "Breast composition: ACR __.\nNo mass, architectural distortion or suspicious calcification.\nSkin and nipples are normal.\nNo axillary lymphadenopathy.\nBI-RADS category: __.",
        ),
    ]
}

const ROOMS: [(&str, &str); 3] = [("X-ray room", "xray,mammography"), ("USG room", "ultrasound"), ("CT & MRI", "ct,mri")];

/// The starter catalog and three rooms per clinic, once (catalog) and per clinic without rooms.
pub async fn provision(db: &Db) -> Result<()> {
    let have: i64 = sqlx::query_scalar("SELECT CAST(COUNT(*) AS BIGINT) FROM radiology_services").fetch_one(db.pool()).await?;
    let bare: i64 = sqlx::query_scalar(
        "SELECT CAST(COUNT(*) AS BIGINT) FROM clinics c WHERE c.deleted_at IS NULL AND NOT EXISTS (SELECT 1 FROM scan_rooms r WHERE r.clinic_id = c.id)",
    )
    .fetch_one(db.pool())
    .await?;
    if have > 0 && bare == 0 {
        return Ok(());
    }
    let mut tx = db.begin().await?;
    let have: i64 = sqlx::query_scalar("SELECT CAST(COUNT(*) AS BIGINT) FROM radiology_services").fetch_one(&mut *tx.tx).await?;
    if have == 0 {
        for (sort, (code, name, modality, site, minutes, price, contrast, prep, template)) in seeds().into_iter().enumerate() {
            let service = service(&mut tx, code, name, price * 100).await?;
            insert(
                &mut tx,
                "radiology_services",
                &new_id(),
                &[
                    ("service_id", V::T(Some(&service))),
                    ("code", V::T(Some(code))),
                    ("name", V::T(Some(name))),
                    ("modality", V::T(Some(modality))),
                    ("body_site", V::T(Some(site))),
                    ("duration_minutes", V::N(Some(minutes))),
                    ("contrast", V::N(Some(contrast as i64))),
                    ("preparation", V::T(prep)),
                    ("report_template", V::T(Some(template))),
                    ("is_active", V::N(Some(1))),
                    ("sort", V::N(Some(sort as i64))),
                ],
            )
            .await?;
        }
    }
    let bare: Vec<String> =
        sqlx::query_scalar("SELECT c.id FROM clinics c WHERE c.deleted_at IS NULL AND NOT EXISTS (SELECT 1 FROM scan_rooms r WHERE r.clinic_id = c.id)")
            .fetch_all(&mut *tx.tx)
            .await?;
    for clinic in bare {
        for (sort, (name, modalities)) in ROOMS.into_iter().enumerate() {
            insert(
                &mut tx,
                "scan_rooms",
                &new_id(),
                &[("clinic_id", V::T(Some(&clinic))), ("name", V::T(Some(name))), ("modalities", V::T(Some(modalities))), ("sort", V::N(Some(sort as i64)))],
            )
            .await?;
        }
    }
    tx.commit().await
}

/// The billing service `RAD-<code>` holding the price (paise); reused when it exists.
pub(crate) async fn service(tx: &mut Tx, code: &str, name: &str, price: i64) -> Result<String> {
    let code = format!("RAD-{code}");
    if let Some(id) = sqlx::query_scalar::<_, String>(&tx.sql("SELECT id FROM services WHERE code = ?")).bind(&code).fetch_optional(&mut *tx.tx).await? {
        return Ok(id);
    }
    let id = new_id();
    insert(
        tx,
        "services",
        &id,
        &[
            ("code", V::T(Some(&code))),
            ("name", V::T(Some(name))),
            ("category", V::T(Some("Radiology"))),
            ("module", V::T(Some("radiology"))),
            ("default_price", V::N(Some(price))),
            ("tax_rate", V::N(Some(0))),
            ("is_practitioner_fee", V::N(Some(0))),
            ("is_active", V::N(Some(1))),
        ],
    )
    .await?;
    Ok(id)
}

// ---------------------------------------------------------------- orders

#[derive(Debug, Clone, Deserialize, Default)]
pub struct NewScanOrder {
    pub patient_id: String,
    /// Catalog scan ids.
    pub scans: Vec<String>,
    pub referring_doctor_id: Option<String>,
    pub referring_doctor_name: Option<String>,
    #[serde(default)]
    pub urgent: bool,
    pub clinical_notes: Option<String>,
    pub payment: Option<PaymentIn>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Registered {
    pub order_id: String,
    pub order_no: String,
    /// The first scan, to open after registering.
    pub exam_id: String,
    pub bill: InvoiceOut,
}

async fn orderable(tx: &mut Tx, ids: &[String]) -> Result<Vec<Scan>> {
    if ids.is_empty() {
        return Err(StoreError::Invalid("Pick at least one scan".into()));
    }
    let mut out: Vec<Scan> = Vec::new();
    for id in ids {
        let s = scan_by_id(tx, id).await?;
        if s.is_active == 0 {
            return Err(StoreError::Invalid(format!("{} is not in use any more; choose another scan", s.name)));
        }
        if !out.iter().any(|o| o.id == s.id) {
            out.push(s);
        }
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
async fn new_order(
    tx: &mut Tx,
    clinic_id: &str,
    patient_id: &str,
    encounter_id: Option<&str>,
    source: &str,
    practitioner: Option<&str>,
    referring: (Option<&str>, Option<&str>),
    urgent: bool,
    notes: Option<&str>,
    scans: &[Scan],
    user_id: Option<&str>,
) -> Result<(String, String, Vec<String>)> {
    let id = new_id();
    let order_no = tx.issue_number(numbering::SCAN_ORDER, clinic_id).await?;
    insert(
        tx,
        "scan_orders",
        &id,
        &[
            ("order_no", V::T(Some(&order_no))),
            ("clinic_id", V::T(Some(clinic_id))),
            ("patient_id", V::T(Some(patient_id))),
            ("encounter_id", V::T(encounter_id)),
            ("source", V::T(Some(source))),
            ("practitioner_id", V::T(practitioner)),
            ("referring_doctor_id", V::T(referring.0)),
            ("referring_doctor_name", V::T(referring.1)),
            ("priority", V::T(Some(if urgent { "urgent" } else { "routine" }))),
            ("clinical_notes", V::T(notes)),
            ("status", V::T(Some("open"))),
            ("invoice_id", V::T(None)),
            ("created_by", V::T(user_id)),
            ("created_at", V::N(Some(now_ms()))),
        ],
    )
    .await?;
    let mut exams = Vec::new();
    for s in scans {
        let exam = new_id();
        let accession = tx.issue_number(numbering::SCAN_EXAM, clinic_id).await?;
        insert(
            tx,
            "scan_exams",
            &exam,
            &[
                ("scan_order_id", V::T(Some(&id))),
                ("radiology_service_id", V::T(Some(&s.id))),
                ("accession_no", V::T(Some(&accession))),
                ("status", V::T(Some("to_book"))),
                ("duration_minutes", V::N(Some(s.duration_minutes))),
            ],
        )
        .await?;
        exams.push(exam);
    }
    Ok((id, order_no, exams))
}

/// Walk-in or outside referral at the scan desk: the order, one scan each, and the bill (paid now or left due).
pub async fn register(tx: &mut Tx, n: &NewScanOrder, user_id: &str, clinic_id: &str, is_admin: bool, max_discount_pct: i64) -> Result<Registered> {
    let scans = orderable(tx, &n.scans).await?;
    let trimmed = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let (ref_id, ref_name) = referrer(tx, n.referring_doctor_id.clone(), trimmed(&n.referring_doctor_name)).await?;
    let notes = trimmed(&n.clinical_notes);
    let (order_id, order_no, exams) = new_order(
        tx,
        clinic_id,
        &n.patient_id,
        None,
        "walk_in",
        None,
        (ref_id.as_deref(), ref_name.as_deref()),
        n.urgent,
        notes.as_deref(),
        &scans,
        Some(user_id),
    )
    .await?;
    let extra: Vec<ExtraLine> =
        scans.iter().filter_map(|s| s.service_id.clone()).map(|service_id| ExtraLine { service_id, quantity: 1, practitioner_id: None }).collect();
    let bill = CounterBill {
        patient_id: n.patient_id.clone(),
        encounter_id: None,
        invoice_id: None,
        charges: vec![],
        extra,
        packages: vec![],
        discount_pct: 0,
        credit_account_id: None,
        payment: n.payment.clone(),
        collect_dues: false,
    };
    let out = billing::bill_for(tx, &bill, user_id, Some(clinic_id), is_admin, max_discount_pct, "radiology").await?;
    update(tx, "scan_orders", &order_id, &[("invoice_id", V::T(Some(&out.invoice_id)))]).await?;
    Ok(Registered { order_id, order_no, exam_id: exams[0].clone(), bill: out })
}

/// The doctor's scans from Complete: one order for the visit, charged on the visit's bill; the scan desk is told.
pub(crate) async fn order_from_visit(tx: &mut Tx, encounter_id: &str, scan_ids: &[String], urgent: bool, user_id: Option<&str>) -> Result<Option<String>> {
    if scan_ids.is_empty() {
        return Ok(None);
    }
    let scans = orderable(tx, scan_ids).await?;
    let (clinic_id, patient_id, doctor): (String, String, Option<String>) =
        sqlx::query_as(&tx.sql("SELECT clinic_id, patient_id, practitioner_id FROM encounters WHERE id = ?")).bind(encounter_id).fetch_one(&mut *tx.tx).await?;
    let (id, _, _) =
        new_order(tx, &clinic_id, &patient_id, Some(encounter_id), "doctor", doctor.as_deref(), (None, None), urgent, None, &scans, user_id).await?;
    let charges: Vec<ChargeIn> = scans.iter().filter_map(|s| s.service_id.clone()).map(|service_id| ChargeIn { service_id, qty: 1 }).collect();
    encounters::add_charges(tx, encounter_id, &charges, user_id).await?;
    let draft: Option<String> = sqlx::query_scalar(&tx.sql("SELECT id FROM invoices WHERE encounter_id = ? AND status = 'draft' AND deleted_at IS NULL"))
        .bind(encounter_id)
        .fetch_optional(&mut *tx.tx)
        .await?;
    update(tx, "scan_orders", &id, &[("invoice_id", V::T(draft.as_deref()))]).await?;
    tell_desk(tx, &clinic_id, &scans, urgent).await?;
    Ok(Some(id))
}

async fn tell_desk(tx: &mut Tx, clinic_id: &str, scans: &[Scan], urgent: bool) -> Result<()> {
    notifications::notify(
        tx,
        New {
            to: To::Role(Role::RadiologyTechnician),
            clinic_id: Some(clinic_id),
            kind: "radiology.order",
            title: "New scan to book".into(),
            body: scans.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", "),
            action_url: Some("/scans".into()),
            urgent,
        },
    )
    .await?;
    Ok(())
}

/// The scans of a health package, when it is billed: one order on that bill. `service_ids` are the package's services;
/// those that are not scans are left out.
pub(crate) async fn order_from_package(tx: &mut Tx, service_ids: &[String], clinic_id: &str, on: &super::packages::Billed<'_>) -> Result<()> {
    let mut ids: Vec<String> = Vec::new();
    for s in service_ids {
        let found: Option<String> = sqlx::query_scalar(&tx.sql("SELECT id FROM radiology_services WHERE service_id = ? AND deleted_at IS NULL"))
            .bind(s)
            .fetch_optional(&mut *tx.tx)
            .await?;
        ids.extend(found);
    }
    if ids.is_empty() {
        return Ok(());
    }
    let scans = orderable(tx, &ids).await?;
    let doctor: Option<String> = match on.encounter_id {
        Some(e) => sqlx::query_scalar(&tx.sql("SELECT practitioner_id FROM encounters WHERE id = ?")).bind(e).fetch_one(&mut *tx.tx).await?,
        None => None,
    };
    let (id, _, _) =
        new_order(tx, clinic_id, on.patient_id, on.encounter_id, "package", doctor.as_deref(), (None, None), false, Some(on.name), &scans, Some(on.user_id))
            .await?;
    update(tx, "scan_orders", &id, &[("invoice_id", V::T(Some(on.invoice_id)))]).await?;
    tell_desk(tx, clinic_id, &scans, false).await
}

// ---------------------------------------------------------------- work queue (one card per scan)

pub const STAGES: [(&str, &str); 6] =
    [("book", "To book"), ("today", "Today"), ("upcoming", "Upcoming"), ("scanning", "Scanning"), ("report", "To report"), ("reported", "Reported")];

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Card {
    pub id: String,
    pub accession_no: String,
    pub status: String,
    pub scan: String,
    pub modality: String,
    pub starts_at: Option<i64>,
    pub room: Option<String>,
    pub order_id: String,
    pub order_no: String,
    pub priority: String,
    pub patient_id: String,
    pub patient_name: String,
    pub mrn: String,
    pub gender: Option<String>,
    #[serde(skip)]
    pub birth_date: Option<String>,
    #[sqlx(skip)]
    pub age: Option<i64>,
    pub doctor: Option<String>,
    pub source: String,
    pub created_at: i64,
}

const CARD: &str = "SELECT e.id, e.accession_no, e.status, r.name AS scan, r.modality, e.starts_at, rm.name AS room, o.id AS order_id, o.order_no, \
    o.priority, p.id AS patient_id, p.full_name AS patient_name, p.mrn, p.gender, p.birth_date, COALESCE(d.name, o.referring_doctor_name) AS doctor, \
    o.source, o.created_at \
    FROM scan_exams e JOIN scan_orders o ON o.id = e.scan_order_id JOIN radiology_services r ON r.id = e.radiology_service_id \
    JOIN patients p ON p.id = o.patient_id LEFT JOIN scan_rooms rm ON rm.id = e.room_id LEFT JOIN practitioners d ON d.id = o.practitioner_id";

/// The WHERE part of a stage (with `?` for today's start and end where needed) and its order.
fn stage_sql(stage: &str) -> (&'static str, &'static str, usize) {
    match stage {
        "book" => ("e.status = 'to_book'", "CASE WHEN o.priority = 'urgent' THEN 0 ELSE 1 END, o.created_at", 0),
        "today" => ("e.status = 'booked' AND e.starts_at < ?", "e.starts_at", 1),
        "upcoming" => ("e.status = 'booked' AND e.starts_at >= ?", "e.starts_at", 1),
        "scanning" => ("e.status = 'in_progress'", "e.started_at", 0),
        "report" => ("e.status = 'done'", "CASE WHEN o.priority = 'urgent' THEN 0 ELSE 1 END, e.done_at", 0),
        _ => ("e.status = 'reported' AND e.updated_at >= 0 AND e.done_at >= ?", "e.done_at DESC", 2),
    }
}

/// One room's day: its scans by time.
#[derive(Debug, Clone, Serialize)]
pub struct RoomDay {
    pub id: String,
    pub clinic_id: String,
    pub name: String,
    pub scans: Vec<BookedScan>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BookedScan {
    #[serde(flatten)]
    pub card: Card,
    pub ends_at: i64,
}

/// A day by room (today's "schedule"): every room, free ones too, and a removed room while it still has scans that day.
pub async fn day_by_room(db: &Db, day: &str) -> Result<Vec<RoomDay>> {
    provision(db).await?;
    let from = midnight(day)?;
    let of_day = "e.deleted_at IS NULL AND e.status <> 'cancelled' AND e.starts_at >= ? AND e.starts_at < ?";
    let cards: Vec<Card> =
        sqlx::query_as(&db.sql(&format!("{CARD} WHERE {of_day} ORDER BY e.starts_at, e.id"))).bind(from).bind(from + 86_400_000).fetch_all(db.pool()).await?;
    let places: Vec<(String, Option<String>, i64)> =
        sqlx::query_as(&db.sql(&format!("SELECT e.id, e.room_id, e.duration_minutes FROM scan_exams e WHERE {of_day}")))
            .bind(from)
            .bind(from + 86_400_000)
            .fetch_all(db.pool())
            .await?;
    let rooms: Vec<(String, String, String, Option<i64>)> =
        sqlx::query_as("SELECT id, clinic_id, name, deleted_at FROM scan_rooms ORDER BY clinic_id, sort, name").fetch_all(db.pool()).await?;
    let mut out: Vec<RoomDay> = Vec::new();
    for (id, clinic_id, name, removed) in rooms {
        let mut scans = Vec::new();
        for c in &cards {
            let Some((_, _, minutes)) = places.iter().find(|p| p.0 == c.id && p.1.as_deref() == Some(id.as_str())) else { continue };
            let mut card = c.clone();
            card.age = card.birth_date.as_deref().and_then(|b| super::patients::age_on(b, &today()));
            scans.push(BookedScan { ends_at: card.starts_at.unwrap_or(from) + minutes * MINUTE, card });
        }
        if removed.is_none() || !scans.is_empty() {
            out.push(RoomDay { id, clinic_id, name, scans });
        }
    }
    Ok(out)
}

/// Counts per stage and the scans in one stage. `search` matches the scan no. (slip barcode), order no., MRN, name, phone.
pub async fn worklist(db: &Db, stage: &str, search: Option<&str>) -> Result<(Vec<(String, i64)>, Vec<Card>)> {
    provision(db).await?;
    let tomorrow = day_start_ms() + 86_400_000;
    let week_ago = day_start_ms() - 7 * 86_400_000;
    let arg = |n: usize| if n == 1 { tomorrow } else { week_ago };
    let mut counts = Vec::new();
    for (key, _) in STAGES {
        let (w, _, n) = stage_sql(key);
        let q = db.sql(&format!("SELECT CAST(COUNT(*) AS BIGINT) FROM scan_exams e WHERE e.deleted_at IS NULL AND {w}"));
        let mut query = sqlx::query_scalar::<_, i64>(&q);
        if n > 0 {
            query = query.bind(arg(n));
        }
        counts.push((key.to_string(), query.fetch_one(db.pool()).await?));
    }
    let search = search.map(str::trim).filter(|s| !s.is_empty());
    let (w, order, n) = stage_sql(stage);
    let q = match search {
        Some(_) => format!(
            "{CARD} WHERE e.deleted_at IS NULL AND e.status <> 'cancelled' AND (e.accession_no = ? OR o.order_no = ? OR p.mrn = ? OR LOWER(p.full_name) LIKE ? \
             OR p.phone_e164 LIKE ?) ORDER BY o.created_at DESC LIMIT 50"
        ),
        None => format!("{CARD} WHERE e.deleted_at IS NULL AND {w} ORDER BY {order} LIMIT 200"),
    };
    let sql = db.sql(&q);
    let mut query = sqlx::query_as::<_, Card>(&sql);
    if let Some(s) = search {
        let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
        query = query
            .bind(s.to_uppercase())
            .bind(s.to_uppercase())
            .bind(s.to_uppercase())
            .bind(format!("%{}%", s.to_lowercase()))
            .bind(format!("%{}", if digits.is_empty() { "-" } else { &digits }));
    } else if n > 0 {
        query = query.bind(arg(n));
    }
    let mut cards = query.fetch_all(db.pool()).await?;
    for c in &mut cards {
        c.age = c.birth_date.as_deref().and_then(|b| super::patients::age_on(b, &today()));
    }
    Ok((counts, cards))
}

// ---------------------------------------------------------------- one scan

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Report {
    pub id: String,
    pub report_version: i64,
    pub status: String,
    pub findings: Option<String>,
    pub impression: Option<String>,
    pub advice: Option<String>,
    pub urgent: i64,
    pub signed_by: Option<String>,
    pub signed_at: Option<i64>,
    pub amendment_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Exam {
    #[serde(flatten)]
    pub card: Card,
    pub radiology_service_id: String,
    pub room_id: Option<String>,
    pub duration_minutes: i64,
    pub preparation: Option<String>,
    pub clinical_notes: Option<String>,
    pub started_at: Option<i64>,
    pub done_at: Option<i64>,
    pub notes: Option<String>,
    /// Newest first.
    pub reports: Vec<Report>,
    pub images: Vec<ScanImage>,
    pub bill_total: Option<i64>,
    pub bill_balance: Option<i64>,
    pub bill_status: Option<String>,
}

const REPORT_COLS: &str = "id, report_version, status, findings, impression, advice, urgent, signed_by, signed_at, amendment_reason FROM scan_reports";

pub async fn exam(db: &Db, id: &str) -> Result<Exam> {
    let mut tx = db.begin().await?;
    let e = exam_in(&mut tx, id).await?;
    tx.commit().await?;
    Ok(e)
}

async fn exam_in(tx: &mut Tx, id: &str) -> Result<Exam> {
    let mut card: Card = sqlx::query_as(&tx.sql(&format!("{CARD} WHERE e.id = ? AND e.deleted_at IS NULL")))
        .bind(id)
        .fetch_optional(&mut *tx.tx)
        .await?
        .ok_or(StoreError::NotFound)?;
    card.age = card.birth_date.as_deref().and_then(|b| super::patients::age_on(b, &today()));
    #[allow(clippy::type_complexity)]
    let (service_id, room_id, minutes, prep, notes_c, started, done, notes, invoice_id): (
        String,
        Option<String>,
        i64,
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<i64>,
        Option<String>,
        Option<String>,
    ) = sqlx::query_as(&tx.sql(
        "SELECT e.radiology_service_id, e.room_id, e.duration_minutes, r.preparation, o.clinical_notes, e.started_at, e.done_at, e.notes, o.invoice_id \
         FROM scan_exams e JOIN scan_orders o ON o.id = e.scan_order_id JOIN radiology_services r ON r.id = e.radiology_service_id WHERE e.id = ?",
    ))
    .bind(id)
    .fetch_one(&mut *tx.tx)
    .await?;
    let reports: Vec<Report> =
        sqlx::query_as(&tx.sql(&format!("SELECT {REPORT_COLS} WHERE scan_exam_id = ? AND deleted_at IS NULL ORDER BY report_version DESC")))
            .bind(id)
            .fetch_all(&mut *tx.tx)
            .await?;
    let mut bill: Option<(i64, i64, String)> = match &invoice_id {
        Some(inv) => sqlx::query_as(&tx.sql("SELECT total, balance, status FROM invoices WHERE id = ?")).bind(inv).fetch_optional(&mut *tx.tx).await?,
        None => None,
    };
    if let (Some(b), Some(inv)) = (bill.as_mut(), &invoice_id)
        && b.2 == "draft"
    {
        let sum: i64 = sqlx::query_scalar(
            &tx.sql("SELECT CAST(COALESCE(SUM(unit_price * quantity), 0) AS BIGINT) FROM invoice_items WHERE invoice_id = ? AND deleted_at IS NULL"),
        )
        .bind(inv)
        .fetch_one(&mut *tx.tx)
        .await?;
        *b = (sum, sum, "draft".into());
    }
    Ok(Exam {
        card,
        radiology_service_id: service_id,
        room_id,
        duration_minutes: minutes,
        preparation: prep,
        clinical_notes: notes_c,
        started_at: started,
        done_at: done,
        notes,
        reports,
        images: images_in(tx, id).await?,
        bill_total: bill.as_ref().map(|b| b.0),
        bill_balance: bill.as_ref().map(|b| b.1),
        bill_status: bill.map(|b| b.2),
    })
}

async fn status_of(tx: &mut Tx, id: &str) -> Result<(String, String, i64)> {
    sqlx::query_as(&tx.sql("SELECT status, scan_order_id, duration_minutes FROM scan_exams WHERE id = ? AND deleted_at IS NULL"))
        .bind(id)
        .fetch_optional(&mut *tx.tx)
        .await?
        .ok_or(StoreError::NotFound)
}

// ---------------------------------------------------------------- booking

#[derive(Debug, Clone, Serialize)]
pub struct Slot {
    pub starts_at: i64,
    /// "10:40" India time.
    pub label: String,
    pub free: bool,
    /// Why the clinic is closed then.
    pub closed: Option<String>,
}

/// Start times in a room on a day, every `minutes` from 08:00 to 20:00; taken ones (overlapping a booked or started
/// scan, other than `except`), past ones and those while the clinic is closed are not free.
pub async fn slots(db: &Db, room_id: &str, day: &str, minutes: i64, except: Option<&str>) -> Result<Vec<Slot>> {
    let minutes = minutes.clamp(5, 240);
    let start = midnight(day)?;
    let busy: Vec<(i64, i64)> = sqlx::query_as(&db.sql(
        "SELECT starts_at, duration_minutes FROM scan_exams WHERE room_id = ? AND status IN ('booked', 'in_progress') AND starts_at >= ? AND starts_at < ? \
         AND id <> ? AND deleted_at IS NULL",
    ))
    .bind(room_id)
    .bind(start - 86_400_000)
    .bind(start + 86_400_000)
    .bind(except.unwrap_or(""))
    .fetch_all(db.pool())
    .await?;
    let clinic: Option<String> = sqlx::query_scalar(&db.sql("SELECT clinic_id FROM scan_rooms WHERE id = ?")).bind(room_id).fetch_optional(db.pool()).await?;
    let closures = super::closures::on_day(db, clinic.as_deref().unwrap_or(""), day).await?;
    let now = now_ms();
    let mut out = Vec::new();
    let mut m = DAY_OPENS;
    while m + minutes <= DAY_CLOSES {
        let at = start + m * MINUTE;
        let end = at + minutes * MINUTE;
        let clash = busy.iter().any(|(s, d)| at < s + d * MINUTE && *s < end);
        let (from, to) = (local(at), local(end));
        let closed = closures.iter().find(|c| c.starts_at < to && c.ends_at > from).map(|c| c.reason.clone());
        out.push(Slot { starts_at: at, label: format!("{:02}:{:02}", m / 60, m % 60), free: closed.is_none() && !clash && at >= now - 10 * MINUTE, closed });
        m += minutes;
    }
    Ok(out)
}

/// Book (or move) a scan to a room and time. Refused when it overlaps another scan in that room.
pub async fn book(db: &Db, exam_id: &str, room_id: &str, starts_at: i64) -> Result<Exam> {
    let mut tx = db.begin().await?;
    let (status, _, minutes) = status_of(&mut tx, exam_id).await?;
    if status != "to_book" && status != "booked" {
        return Err(StoreError::Conflict("This scan has started; it cannot be moved".into()));
    }
    let local = (starts_at + IST).rem_euclid(86_400_000) / MINUTE;
    if local < DAY_OPENS || local + minutes > DAY_CLOSES {
        return Err(StoreError::Invalid("Pick a time between 08:00 and 20:00".into()));
    }
    let clinic: Option<String> = sqlx::query_scalar(&tx.sql("SELECT clinic_id FROM scan_rooms WHERE id = ?")).bind(room_id).fetch_optional(&mut *tx.tx).await?;
    if let Some(why) = super::closures::reason_between(&mut tx, clinic.as_deref().unwrap_or(""), starts_at, starts_at + minutes * MINUTE).await? {
        return Err(StoreError::Conflict(format!("The clinic is closed then: {why}. Pick another time")));
    }
    let clash: i64 = sqlx::query_scalar(&tx.sql(
        "SELECT CAST(COUNT(*) AS BIGINT) FROM scan_exams WHERE room_id = ? AND id <> ? AND status IN ('booked', 'in_progress') AND deleted_at IS NULL \
         AND starts_at < ? AND starts_at + duration_minutes * 60000 > ?",
    ))
    .bind(room_id)
    .bind(exam_id)
    .bind(starts_at + minutes * MINUTE)
    .bind(starts_at)
    .fetch_one(&mut *tx.tx)
    .await?;
    if clash > 0 {
        return Err(StoreError::Conflict("That time is taken in this room; pick another".into()));
    }
    update(&mut tx, "scan_exams", exam_id, &[("room_id", V::T(Some(room_id))), ("starts_at", V::N(Some(starts_at))), ("status", V::T(Some("booked")))]).await?;
    let e = exam_in(&mut tx, exam_id).await?;
    tx.commit().await?;
    Ok(e)
}

/// Cancel a scan not started yet (reason required). Its bill line stays for billing to refund or void.
pub async fn cancel(db: &Db, exam_id: &str, reason: &str) -> Result<Exam> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Say why the scan is cancelled".into()));
    }
    let mut tx = db.begin().await?;
    cancel_in(&mut tx, exam_id, reason).await?;
    let e = exam_in(&mut tx, exam_id).await?;
    tx.commit().await?;
    Ok(e)
}

pub(crate) async fn cancel_in(tx: &mut Tx, exam_id: &str, reason: &str) -> Result<()> {
    let (status, order_id, _) = status_of(tx, exam_id).await?;
    if status != "to_book" && status != "booked" {
        return Err(StoreError::Conflict("A scan that has started cannot be cancelled".into()));
    }
    update(tx, "scan_exams", exam_id, &[("status", V::T(Some("cancelled"))), ("cancel_reason", V::T(Some(reason)))]).await?;
    close_order_if_done(tx, &order_id).await
}

async fn close_order_if_done(tx: &mut Tx, order_id: &str) -> Result<()> {
    let open: i64 = sqlx::query_scalar(
        &tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM scan_exams WHERE scan_order_id = ? AND status NOT IN ('reported', 'cancelled') AND deleted_at IS NULL"),
    )
    .bind(order_id)
    .fetch_one(&mut *tx.tx)
    .await?;
    if open == 0 {
        let reported: i64 = sqlx::query_scalar(&tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM scan_exams WHERE scan_order_id = ? AND status = 'reported'"))
            .bind(order_id)
            .fetch_one(&mut *tx.tx)
            .await?;
        update(tx, "scan_orders", order_id, &[("status", V::T(Some(if reported > 0 { "done" } else { "cancelled" })))]).await?;
    }
    Ok(())
}

// ---------------------------------------------------------------- scanning

/// Start the scan (a walk-in may start without booking).
pub async fn start(db: &Db, exam_id: &str, user_id: &str) -> Result<Exam> {
    let mut tx = db.begin().await?;
    let (status, _, _) = status_of(&mut tx, exam_id).await?;
    if status != "to_book" && status != "booked" {
        return Err(StoreError::Conflict("This scan has already started".into()));
    }
    super::pay_first::check(&mut tx, "scan_start", exam_id).await?;
    update(&mut tx, "scan_exams", exam_id, &[("status", V::T(Some("in_progress"))), ("started_at", V::N(Some(now_ms()))), ("started_by", V::T(Some(user_id)))])
        .await?;
    let e = exam_in(&mut tx, exam_id).await?;
    tx.commit().await?;
    Ok(e)
}

/// The scan is done: the draft report opens from the scan's template and the radiologists are told.
pub async fn done(db: &Db, exam_id: &str, notes: Option<&str>, user_id: &str) -> Result<Exam> {
    let mut tx = db.begin().await?;
    let (status, _, _) = status_of(&mut tx, exam_id).await?;
    if status != "in_progress" {
        return Err(StoreError::Conflict("Start the scan first".into()));
    }
    let notes = notes.map(str::trim).filter(|s| !s.is_empty());
    update(
        &mut tx,
        "scan_exams",
        exam_id,
        &[("status", V::T(Some("done"))), ("done_at", V::N(Some(now_ms()))), ("done_by", V::T(Some(user_id))), ("notes", V::T(notes))],
    )
    .await?;
    let (template, name, clinic, urgent): (Option<String>, String, String, String) = sqlx::query_as(&tx.sql(
        "SELECT r.report_template, r.name, o.clinic_id, o.priority FROM scan_exams e JOIN radiology_services r ON r.id = e.radiology_service_id \
         JOIN scan_orders o ON o.id = e.scan_order_id WHERE e.id = ?",
    ))
    .bind(exam_id)
    .fetch_one(&mut *tx.tx)
    .await?;
    insert(
        &mut tx,
        "scan_reports",
        &new_id(),
        &[
            ("scan_exam_id", V::T(Some(exam_id))),
            ("report_version", V::N(Some(1))),
            ("status", V::T(Some("draft"))),
            ("findings", V::T(template.as_deref())),
            ("impression", V::T(None)),
            ("advice", V::T(None)),
            ("urgent", V::N(Some((urgent == "urgent") as i64))),
            ("signed_by", V::T(None)),
            ("signed_at", V::N(None)),
            ("amendment_reason", V::T(None)),
            ("superseded_by_id", V::T(None)),
            ("snapshot", V::T(None)),
        ],
    )
    .await?;
    notifications::notify(
        &mut tx,
        New {
            to: To::Role(Role::Radiologist),
            clinic_id: Some(&clinic),
            kind: "radiology.to_report",
            title: "Scan ready to report".into(),
            body: name,
            action_url: Some("/scans".into()),
            urgent: urgent == "urgent",
        },
    )
    .await?;
    let e = exam_in(&mut tx, exam_id).await?;
    tx.commit().await?;
    Ok(e)
}

// ---------------------------------------------------------------- reports

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ReportIn {
    pub findings: Option<String>,
    pub impression: Option<String>,
    pub advice: Option<String>,
    #[serde(default)]
    pub urgent: bool,
}

fn clean(s: &Option<String>) -> Option<String> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// Save the draft (it saves itself while the radiologist types).
pub async fn save_report(db: &Db, exam_id: &str, r: &ReportIn) -> Result<Report> {
    let mut tx = db.begin().await?;
    let draft: Option<String> = sqlx::query_scalar(&tx.sql("SELECT id FROM scan_reports WHERE scan_exam_id = ? AND status = 'draft' AND deleted_at IS NULL"))
        .bind(exam_id)
        .fetch_optional(&mut *tx.tx)
        .await?;
    let id = draft.ok_or_else(|| StoreError::Conflict("There is no draft: the scan is not done, or the report is signed".into()))?;
    let (f, i, a) = (clean(&r.findings), clean(&r.impression), clean(&r.advice));
    update(
        &mut tx,
        "scan_reports",
        &id,
        &[("findings", V::T(f.as_deref())), ("impression", V::T(i.as_deref())), ("advice", V::T(a.as_deref())), ("urgent", V::N(Some(r.urgent as i64)))],
    )
    .await?;
    let out = report_in(&mut tx, &id).await?;
    tx.commit().await?;
    Ok(out)
}

async fn report_in(tx: &mut Tx, id: &str) -> Result<Report> {
    Ok(sqlx::query_as(&tx.sql(&format!("SELECT {REPORT_COLS} WHERE id = ?"))).bind(id).fetch_one(&mut *tx.tx).await?)
}

/// What a signed report froze: who, what scan, findings, impression, advice.
async fn snapshot(tx: &mut Tx, exam_id: &str, r: &ReportIn, user_id: &str) -> Result<String> {
    let e = exam_in(tx, exam_id).await?;
    let signer: Option<String> = sqlx::query_scalar(&tx.sql("SELECT name FROM users WHERE id = ?")).bind(user_id).fetch_optional(&mut *tx.tx).await?;
    Ok(json!({
        "patient": e.card.patient_name, "mrn": e.card.mrn, "age": e.card.age, "gender": e.card.gender,
        "scan": e.card.scan, "accession_no": e.card.accession_no, "order_no": e.card.order_no, "doctor": e.card.doctor,
        "scanned_at": e.done_at, "findings": clean(&r.findings), "impression": clean(&r.impression), "advice": clean(&r.advice),
        "signed_by": signer, "signed_at": now_ms(),
    })
    .to_string())
}

async fn tell_doctor(tx: &mut Tx, exam_id: &str, title: &str, urgent: bool) -> Result<()> {
    let (user, clinic, scan, patient): (Option<String>, String, String, String) = sqlx::query_as(&tx.sql(
        "SELECT d.user_id, o.clinic_id, r.name, p.full_name FROM scan_exams e JOIN scan_orders o ON o.id = e.scan_order_id \
         JOIN radiology_services r ON r.id = e.radiology_service_id JOIN patients p ON p.id = o.patient_id \
         LEFT JOIN practitioners d ON d.id = o.practitioner_id WHERE e.id = ?",
    ))
    .bind(exam_id)
    .fetch_one(&mut *tx.tx)
    .await?;
    if let Some(user) = user {
        notifications::notify(
            tx,
            New {
                to: To::User(&user),
                clinic_id: Some(&clinic),
                kind: "radiology.report",
                title: title.into(),
                body: format!("{patient}: {scan}"),
                action_url: Some("/consult".into()),
                urgent,
            },
        )
        .await?;
    }
    Ok(())
}

/// Sign: needs an impression; freezes the version, marks the scan reported and tells the doctor (urgent if flagged).
pub async fn sign(db: &Db, exam_id: &str, r: &ReportIn, user_id: &str) -> Result<Report> {
    if clean(&r.impression).is_none() {
        return Err(StoreError::Invalid("Write the impression before signing".into()));
    }
    let mut tx = db.begin().await?;
    let draft: Option<String> = sqlx::query_scalar(&tx.sql("SELECT id FROM scan_reports WHERE scan_exam_id = ? AND status = 'draft' AND deleted_at IS NULL"))
        .bind(exam_id)
        .fetch_optional(&mut *tx.tx)
        .await?;
    let id = draft.ok_or_else(|| StoreError::Conflict("Nothing to sign".into()))?;
    super::pay_first::check(&mut tx, "scan_report", exam_id).await?;
    let snap = snapshot(&mut tx, exam_id, r, user_id).await?;
    let (f, i, a) = (clean(&r.findings), clean(&r.impression), clean(&r.advice));
    update(
        &mut tx,
        "scan_reports",
        &id,
        &[
            ("findings", V::T(f.as_deref())),
            ("impression", V::T(i.as_deref())),
            ("advice", V::T(a.as_deref())),
            ("urgent", V::N(Some(r.urgent as i64))),
            ("status", V::T(Some("final"))),
            ("signed_by", V::T(Some(user_id))),
            ("signed_at", V::N(Some(now_ms()))),
            ("snapshot", V::T(Some(&snap))),
        ],
    )
    .await?;
    update(&mut tx, "scan_exams", exam_id, &[("status", V::T(Some("reported")))]).await?;
    let (_, order_id, _) = status_of(&mut tx, exam_id).await?;
    close_order_if_done(&mut tx, &order_id).await?;
    tell_doctor(&mut tx, exam_id, if r.urgent { "Urgent scan report" } else { "Scan report ready" }, r.urgent).await?;
    // General wording only: the scan's name stays off the patient's lock screen.
    let (patient, clinic): (String, String) =
        sqlx::query_as(&tx.sql("SELECT o.patient_id, o.clinic_id FROM scan_exams e JOIN scan_orders o ON o.id = e.scan_order_id WHERE e.id = ?"))
            .bind(exam_id)
            .fetch_one(&mut *tx.tx)
            .await?;
    super::patient_messages::tell(
        &mut tx,
        super::patient_messages::Tell {
            event: "radiology.report_released",
            patient_id: &patient,
            clinic_id: Some(&clinic),
            detail: "your scan".into(),
            key: exam_id.to_owned(),
        },
    )
    .await?;
    let out = report_in(&mut tx, &id).await?;
    tx.commit().await?;
    Ok(out)
}

/// Amend a signed report: a new signed version with the reason; the old one is kept and marked replaced.
pub async fn amend(db: &Db, exam_id: &str, r: &ReportIn, reason: &str, user_id: &str) -> Result<Report> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Say why the report is changed".into()));
    }
    if clean(&r.impression).is_none() {
        return Err(StoreError::Invalid("Write the impression before signing".into()));
    }
    let mut tx = db.begin().await?;
    let last: Option<(String, i64)> = sqlx::query_as(&tx.sql(
        "SELECT id, report_version FROM scan_reports WHERE scan_exam_id = ? AND status IN ('final', 'amended') AND deleted_at IS NULL \
         ORDER BY report_version DESC LIMIT 1",
    ))
    .bind(exam_id)
    .fetch_optional(&mut *tx.tx)
    .await?;
    let (old, version) = last.ok_or_else(|| StoreError::Conflict("Only a signed report can be amended".into()))?;
    let id = new_id();
    let snap = snapshot(&mut tx, exam_id, r, user_id).await?;
    let (f, i, a) = (clean(&r.findings), clean(&r.impression), clean(&r.advice));
    insert(
        &mut tx,
        "scan_reports",
        &id,
        &[
            ("scan_exam_id", V::T(Some(exam_id))),
            ("report_version", V::N(Some(version + 1))),
            ("status", V::T(Some("amended"))),
            ("findings", V::T(f.as_deref())),
            ("impression", V::T(i.as_deref())),
            ("advice", V::T(a.as_deref())),
            ("urgent", V::N(Some(r.urgent as i64))),
            ("signed_by", V::T(Some(user_id))),
            ("signed_at", V::N(Some(now_ms()))),
            ("amendment_reason", V::T(Some(reason))),
            ("superseded_by_id", V::T(None)),
            ("snapshot", V::T(Some(&snap))),
        ],
    )
    .await?;
    update(&mut tx, "scan_reports", &old, &[("status", V::T(Some("superseded"))), ("superseded_by_id", V::T(Some(&id)))]).await?;
    tell_doctor(&mut tx, exam_id, "Scan report amended", r.urgent).await?;
    let out = report_in(&mut tx, &id).await?;
    tx.commit().await?;
    Ok(out)
}

/// Everything the printed report needs: the clinic's head, the frozen snapshot, who signed it and which version.
pub async fn printed(db: &Db, report_id: &str) -> Result<Value> {
    let snapshot = report_snapshot(db, report_id).await?;
    let (clinic, at, version, status, reason): (String, Option<i64>, i64, String, Option<String>) = sqlx::query_as(&db.sql(
        "SELECT o.clinic_id, r.signed_at, r.report_version, r.status, r.amendment_reason FROM scan_reports r JOIN scan_exams e ON e.id = r.scan_exam_id \
         JOIN scan_orders o ON o.id = e.scan_order_id WHERE r.id = ?",
    ))
    .bind(report_id)
    .fetch_one(db.pool())
    .await?;
    Ok(json!({
        "letterhead": super::clinical::clinic_head(db, &clinic).await?, "given_at": at.unwrap_or_default(), "given_by": snapshot["signed_by"].clone(),
        "version": version, "reason": reason, "replaced": status == "superseded", "snapshot": snapshot,
    }))
}

/// A signed version as it was frozen.
pub async fn report_snapshot(db: &Db, report_id: &str) -> Result<Value> {
    let snap: Option<Option<String>> =
        sqlx::query_scalar(&db.sql("SELECT snapshot FROM scan_reports WHERE id = ? AND deleted_at IS NULL")).bind(report_id).fetch_optional(db.pool()).await?;
    let snap = snap.ok_or(StoreError::NotFound)?.ok_or_else(|| StoreError::Conflict("This report is not signed yet".into()))?;
    Ok(serde_json::from_str(&snap).unwrap_or(Value::Null))
}

// ---------------------------------------------------------------- for the consultation

#[derive(Debug, Clone, Serialize)]
pub struct PatientScan {
    pub exam_id: String,
    pub day: String,
    pub scan: String,
    pub status: String,
    pub starts_at: Option<i64>,
    /// The signed impression.
    pub impression: Option<String>,
    pub urgent: bool,
    pub images: Vec<ScanImage>,
}

pub async fn of_patient(db: &Db, patient_id: &str, limit: i64) -> Result<Vec<PatientScan>> {
    #[allow(clippy::type_complexity)]
    let rows: Vec<(String, i64, String, String, Option<i64>, Option<String>, Option<i64>)> = sqlx::query_as(&db.sql(
        "SELECT e.id, o.created_at, r.name, e.status, e.starts_at, \
         (SELECT sr.impression FROM scan_reports sr WHERE sr.scan_exam_id = e.id AND sr.status IN ('final', 'amended') ORDER BY sr.report_version DESC LIMIT 1), \
         (SELECT sr.urgent FROM scan_reports sr WHERE sr.scan_exam_id = e.id AND sr.status IN ('final', 'amended') ORDER BY sr.report_version DESC LIMIT 1) \
         FROM scan_exams e JOIN scan_orders o ON o.id = e.scan_order_id JOIN radiology_services r ON r.id = e.radiology_service_id \
         WHERE o.patient_id = ? AND e.status <> 'cancelled' AND e.deleted_at IS NULL ORDER BY o.created_at DESC LIMIT ?",
    ))
    .bind(patient_id)
    .bind(limit)
    .fetch_all(db.pool())
    .await?;
    let mut out: Vec<PatientScan> = rows
        .into_iter()
        .map(|(exam_id, at, scan, status, starts_at, impression, urgent)| PatientScan {
            images: Vec::new(),
            exam_id,
            day: crate::db::day_of(at),
            scan,
            status,
            starts_at,
            impression,
            urgent: urgent == Some(1),
        })
        .collect();
    let mut tx = db.begin().await?;
    for s in out.iter_mut().filter(|s| matches!(s.status.as_str(), "in_progress" | "done" | "reported")) {
        s.images = images_in(&mut tx, &s.exam_id).await?;
    }
    tx.commit().await?;
    Ok(out)
}

// ---------------------------------------------------------------- images

/// A picture, PDF or DICOM file of a scan. The file itself is one of the patient's documents.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ScanImage {
    pub id: String,
    pub patient_document_id: String,
    pub title: String,
    pub mime: String,
    pub size: i64,
}

async fn images_in(tx: &mut Tx, exam_id: &str) -> Result<Vec<ScanImage>> {
    Ok(sqlx::query_as(&tx.sql(
        "SELECT i.id, i.patient_document_id, pd.title, d.mime, d.size FROM scan_images i JOIN patient_documents pd ON pd.id = i.patient_document_id \
         JOIN documents d ON d.id = pd.document_id WHERE i.scan_exam_id = ? AND i.deleted_at IS NULL AND pd.deleted_at IS NULL ORDER BY i.created_at, i.id",
    ))
    .bind(exam_id)
    .fetch_all(&mut *tx.tx)
    .await?)
}

/// While scanning and until the report is signed. Answers with the patient and the scan's name.
pub async fn images_open(db: &Db, exam_id: &str) -> Result<(String, String)> {
    let e = exam(db, exam_id).await?;
    if !matches!(e.card.status.as_str(), "in_progress" | "done") {
        return Err(StoreError::Conflict("Images are added after the scan starts and before the report is signed".into()));
    }
    Ok((e.card.patient_id, e.card.scan))
}

pub async fn add_image(db: &Db, exam_id: &str, patient_document_id: &str) -> Result<Exam> {
    images_open(db, exam_id).await?;
    let mut tx = db.begin().await?;
    insert(
        &mut tx,
        "scan_images",
        &new_id(),
        &[("scan_exam_id", V::T(Some(exam_id))), ("patient_document_id", V::T(Some(patient_document_id))), ("created_at", V::N(Some(now_ms())))],
    )
    .await?;
    tx.commit().await?;
    exam(db, exam_id).await
}

/// Take a wrong file off the scan. It stays in the patient's documents.
pub async fn remove_image(db: &Db, image_id: &str) -> Result<Exam> {
    let exam_id: Option<String> = sqlx::query_scalar(&db.sql("SELECT scan_exam_id FROM scan_images WHERE id = ? AND deleted_at IS NULL"))
        .bind(image_id)
        .fetch_optional(db.pool())
        .await?;
    let exam_id = exam_id.ok_or(StoreError::NotFound)?;
    images_open(db, &exam_id).await?;
    let mut tx = db.begin().await?;
    update(&mut tx, "scan_images", image_id, &[("deleted_at", V::N(Some(now_ms())))]).await?;
    tx.commit().await?;
    exam(db, &exam_id).await
}

/// (patient, their document) of an image, for opening it.
pub async fn image_document(db: &Db, image_id: &str) -> Result<(String, String)> {
    sqlx::query_as(&db.sql(
        "SELECT pd.patient_id, pd.id FROM scan_images i JOIN patient_documents pd ON pd.id = i.patient_document_id WHERE i.id = ? AND i.deleted_at IS NULL",
    ))
    .bind(image_id)
    .fetch_optional(db.pool())
    .await?
    .ok_or(StoreError::NotFound)
}
