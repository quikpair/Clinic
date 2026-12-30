//! What Lab and Scans print (mock-up docs/mockups/lab-scan-prints.html): sample labels, the scan slip, and reports as
//! they were given.

use super::bookings::day_text;
use super::consult::{Letterhead, print_head};
use crate::api::{self, Data};
use crate::util::clock;
use clinicflow_domain::barcode;
use clinicflow_ui_kit::rs;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::Value;

/// One sticker for a tube.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Label {
    pub patient: String,
    /// "58y M".
    pub about: String,
    pub number: String,
    pub tube: String,
    pub collected_at: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Slip {
    pub clinic: String,
    pub scan: String,
    pub when: Option<String>,
    pub room: Option<String>,
    pub patient: String,
    pub numbers: String,
    pub number: String,
    pub preparation: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(super) struct Given {
    letterhead: Letterhead,
    snapshot: Value,
    given_at: i64,
    given_by: Option<String>,
    version: i64,
    /// Why this version replaced the one before.
    reason: Option<String>,
    /// A newer version exists.
    replaced: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Paper {
    Labels(Vec<Label>),
    Slip(Slip),
    Lab(Box<Given>),
    Scan(Box<Given>),
    Bill(Box<BillPaper>),
    Token(TokenSlip),
}

/// What reception gives a patient at check-in.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TokenSlip {
    pub clinic: String,
    pub token: String,
    pub doctor: String,
    pub patient: String,
    pub at: i64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct BillLine {
    description: String,
    quantity: i64,
    unit_price: i64,
    tax_rate: i64,
    total: i64,
    hsn: Option<String>,
    batch_no: Option<String>,
    expiry: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct BillPayment {
    receipt_no: String,
    method_code: String,
    reference: Option<String>,
    amount: i64,
    paid_at: i64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct BillSums {
    invoice_no: Option<String>,
    status: String,
    patient_name: Option<String>,
    mrn: Option<String>,
    account_name: Option<String>,
    subtotal: i64,
    discount_total: i64,
    tax_total: i64,
    rounding: i64,
    total: i64,
    amount_paid: i64,
    amount_refunded: i64,
    balance: i64,
    payments: Vec<BillPayment>,
}

/// A bill as it is given to the patient, with its receipts.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(super) struct BillPaper {
    letterhead: Letterhead,
    gstin: Option<String>,
    doctor: Option<String>,
    customer: Option<String>,
    issued_at: i64,
    lines: Vec<BillLine>,
    bill: BillSums,
}

/// Fetch a bill and print it.
pub(super) fn print_bill(id: String, printing: RwSignal<Option<Paper>>, error: RwSignal<Option<String>>) {
    spawn_local(async move {
        match api::get::<Data<BillPaper>>(&format!("/billing/bills/{id}/paper")).await {
            Ok(b) => print(Paper::Bill(Box::new(b.data)), printing),
            Err(e) => error.set(Some(e)),
        }
    });
}

fn bill_paper(p: BillPaper) -> impl IntoView {
    let b = p.bill;
    let who = b.patient_name.filter(|n| !n.trim().is_empty()).or(p.customer).unwrap_or_else(|| "Walk-in customer".into());
    let medicines = p.lines.iter().any(|l| l.batch_no.is_some());
    let row = |label: &'static str, amount: String| view! { <tr><td>{label}</td><td class="num">{amount}</td></tr> };
    view! {
        <article class="rx-print rx-letter rx-statement" aria-hidden="true">
            {print_head(p.letterhead)}
            {p.gstin.map(|g| view! { <p>"GSTIN "{g}</p> })}
            <div class="rx-patient"><span><b>{who}</b></span><span>{b.mrn}</span><span>{full_day(p.issued_at)}</span></div>
            <h2>{if b.status == "void" { "Bill (void)" } else { "Bill" }}</h2>
            <p class="rx-no">{b.invoice_no}</p>
            {p.doctor.map(|d| view! { <p>{if d.starts_with("Dr") { d } else { format!("Dr. {d}") }}</p> })}
            {b.account_name.map(|a| view! { <p>"Billed to "<b>{a}</b></p> })}
            <table>
                <thead><tr><th>"Item"</th>{medicines.then(|| view! { <th>"Batch, expiry"</th> })}<th class="num">"Qty"</th><th class="num">"Price"</th><th class="num">"GST"</th><th class="num">"Amount"</th></tr></thead>
                <tbody>{p.lines.into_iter().map(|l| view! {
                    <tr><td>{l.description}{l.hsn.map(|h| view! { <br/><small>"HSN "{h}</small> })}</td>
                        {medicines.then(|| view! { <td>{l.batch_no}{l.expiry.map(|e| format!(", {}", super::stock::month(&e)))}</td> })}
                        <td class="num">{l.quantity}</td><td class="num">{rs(l.unit_price)}</td><td class="num">{format!("{}%", l.tax_rate)}</td><td class="num">{rs(l.total)}</td></tr>
                }).collect_view()}</tbody>
            </table>
            <table class="rx-sums"><tbody>
                {row("Before tax", rs(b.subtotal))}
                {(b.discount_total > 0).then(|| row("Discount", format!("− {}", rs(b.discount_total))))}
                {(b.tax_total > 0).then(|| row("GST", rs(b.tax_total)))}
                {(b.rounding != 0).then(|| row("Round off", rs(b.rounding)))}
                <tr class="rx-total"><td>"Total"</td><td class="num">{rs(b.total)}</td></tr>
                {row("Paid", rs(b.amount_paid))}
                {(b.amount_refunded > 0).then(|| row("Given back", rs(b.amount_refunded)))}
                {(b.balance > 0).then(|| row("Still to pay", rs(b.balance)))}
            </tbody></table>
            {b.payments.into_iter().map(|p| view! {
                <p>{format!("Receipt {}, {}: {}{}", p.receipt_no, super::bills::method_label(&p.method_code), rs(p.amount), p.reference.map(|r| format!(", ref {r}")).unwrap_or_default())}
                    {format!(", {}", full_day(p.paid_at))}</p>
            }).collect_view()}
        </article>
    }
}

/// `24/12 16:08`.
fn short(ms: i64) -> String {
    let d = super::bills::day_of(ms);
    format!("{}/{} {}", d.get(8..10).unwrap_or_default(), d.get(5..7).unwrap_or_default(), clock(ms))
}

fn full_day(ms: i64) -> String {
    let d = super::bills::day_of(ms);
    format!("{} {}, {}", day_text(&d), d.get(..4).unwrap_or_default(), clock(ms))
}

/// Show the paper, print it, and take it away again.
pub(super) fn print(p: Paper, printing: RwSignal<Option<Paper>>) {
    use wasm_bindgen::{JsCast, closure::Closure};
    printing.set(Some(p));
    set_timeout(
        move || {
            let w = window();
            let gone = Closure::once_into_js(move || {
                printing.try_set(None);
            });
            w.set_onafterprint(Some(gone.unchecked_ref()));
            let _ = w.print();
        },
        std::time::Duration::from_millis(300),
    );
}

/// Fetch a given report and print it.
pub(super) fn print_report(path: String, make: fn(Box<Given>) -> Paper, printing: RwSignal<Option<Paper>>, error: RwSignal<Option<String>>) {
    spawn_local(async move {
        match api::get::<Data<Given>>(&path).await {
            Ok(g) => print(make(Box::new(g.data)), printing),
            Err(e) => error.set(Some(e)),
        }
    });
}

/// Bars of a whole number of printer dots: 0.25 mm each when there is room.
fn bars(number: &str) -> impl IntoView + use<> {
    barcode::bars(number).map(|(list, wide)| {
        view! {
            <svg class="bars" viewBox=format!("0 0 {wide} 40") preserveAspectRatio="none" shape-rendering="crispEdges" style=format!("width:{}mm", f64::from(wide) / 4.0)>
                {list.into_iter().map(|(x, w)| view! { <rect x=x y="0" width=w height="40"></rect> }).collect_view()}
            </svg>
        }
    })
}

fn txt(v: &Value, key: &str) -> Option<String> {
    v[key].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}

/// Who it is about, under the clinic's name.
fn about(s: &Value, given_at: i64) -> impl IntoView + use<> {
    let age = s["age"].as_i64().map(|a| format!(" {a} years")).unwrap_or_default();
    let sex = txt(s, "gender").map(|g| format!(", {g}")).unwrap_or_default();
    let doctor = txt(s, "doctor").map(|d| if d.starts_with("Dr") { d } else { format!("Dr. {d}") });
    view! {
        <div class="rx-patient"><span><b>{txt(s, "patient")}</b>{age}{sex}</span><span>{txt(s, "mrn")}</span><span>{full_day(given_at)}</span></div>
        <p>{txt(s, "order_no")}{doctor.map(|d| format!(", asked by {d}"))}</p>
    }
}

fn versions(g: &Given) -> impl IntoView + use<> {
    let changed = (g.version > 1).then(|| format!("Amended report, version {}. {}", g.version, g.reason.clone().unwrap_or_default()));
    view! {
        {g.replaced.then(|| view! { <p><b>"Replaced: a newer version of this report was given."</b></p> })}
        {changed.map(|c| view! { <p><b>{c}</b></p> })}
    }
}

fn lab_report(g: Given) -> impl IntoView {
    let s = &g.snapshot;
    let mut group = String::new();
    let rows = s["rows"].as_array().cloned().unwrap_or_default().into_iter().filter(|r| txt(r, "value").is_some()).map(|r| {
        let (g, name) = (txt(&r, "group").unwrap_or_default(), txt(&r, "name").unwrap_or_default());
        let head = (g != name && g != group).then(|| view! { <tr class="rx-group"><td colspan="4"><b>{g.clone()}</b></td></tr> });
        group = g;
        let flag = txt(&r, "flag_label");
        let value = txt(&r, "value").unwrap_or_default();
        let result = match flag {
            Some(f) => view! { <b>{value}" "{f}</b> }.into_any(),
            None => value.into_any(),
        };
        view! {
            {head}
            <tr><td>{name}{txt(&r, "comment").map(|c| view! { <br/><small>{c}</small> })}</td><td>{result}</td><td>{txt(&r, "unit")}</td><td>{txt(&r, "range")}</td></tr>
        }
    }).collect_view();
    view! {
        <article class="rx-print rx-letter rx-report" aria-hidden="true">
            {print_head(g.letterhead.clone())}
            {about(s, g.given_at)}
            <h2>"Lab report"</h2>
            {versions(&g)}
            <table><thead><tr><th>"Test"</th><th>"Result"</th><th>"Unit"</th><th>"Normal range"</th></tr></thead><tbody>{rows}</tbody></table>
            {txt(s, "conclusion").map(|c| view! { <p><b>"Comment"</b>": "{c}</p> })}
            <footer><span></span><span>"Report given by"<br/><b>{g.given_by.clone()}</b></span></footer>
        </article>
    }
}

fn scan_report(g: Given) -> impl IntoView {
    let s = &g.snapshot;
    let part = |title: &'static str, key: &str| txt(s, key).map(|t| view! { <p><b>{title}</b><br/>{t}</p> });
    view! {
        <article class="rx-print rx-letter rx-report" aria-hidden="true">
            {print_head(g.letterhead.clone())}
            {about(s, g.given_at)}
            <h2>{txt(s, "scan")}</h2>
            <p class="rx-no">{txt(s, "accession_no")}</p>
            {versions(&g)}
            {part("Findings", "findings")}
            {part("Impression", "impression")}
            {part("Advice", "advice")}
            <footer><span></span><span>"Signed by"<br/><b>{g.given_by.clone()}</b></span></footer>
        </article>
    }
}

/// On the page only while it is being printed.
#[component]
pub(super) fn Printing(what: RwSignal<Option<Paper>>) -> impl IntoView {
    move || {
        what.get().map(|p| match p {
            Paper::Labels(list) => view! {
                <article class="rx-print rx-letter rx-labels" aria-hidden="true">
                    <style>"@page{size:50mm 25mm;margin:1mm}"</style>
                    {list.into_iter().map(|l| view! {
                        <div class="rx-label">
                            <div><b>{l.patient}</b><b>{l.about}</b></div>
                            {bars(&l.number)}
                            <div class="rx-code">{l.number.clone()}</div>
                            <div><span>{l.tube}</span><span>{short(l.collected_at)}</span></div>
                        </div>
                    }).collect_view()}
                </article>
            }
            .into_any(),
            Paper::Slip(s) => view! {
                <article class="rx-print rx-letter rx-slip" aria-hidden="true">
                    <style>"@page{size:80mm 150mm;margin:2mm}"</style>
                    <b>{s.clinic}</b><hr/>
                    <h2>{s.scan}</h2>
                    {s.when.map(|w| view! { <p><b>{w}</b></p> })}
                    {s.room.map(|r| view! { <p>{r}</p> })}
                    <hr/>
                    <p><b>{s.patient}</b><br/>{s.numbers}</p>
                    {bars(&s.number)}
                    <div class="rx-code">{s.number.clone()}</div>
                    {s.preparation.map(|p| view! { <div class="rx-prep"><b>"Before your scan"</b><br/>{p}</div> })}
                </article>
            }
            .into_any(),
            Paper::Lab(g) => lab_report(*g).into_any(),
            Paper::Scan(g) => scan_report(*g).into_any(),
            Paper::Bill(b) => bill_paper(*b).into_any(),
            Paper::Token(t) => view! {
                <article class="rx-print rx-letter rx-slip" aria-hidden="true">
                    <style>"@page{size:80mm 100mm;margin:2mm}"</style>
                    <b>{t.clinic}</b><hr/>
                    <p>"Your token"</p><h2 class="rx-token">{t.token}</h2>
                    <p><b>{t.doctor}</b></p><hr/>
                    <p>{t.patient}<br/>{short(t.at)}</p>
                </article>
            }
            .into_any(),
        })
    }
}
