//! Bills, dues and collections (mock-up docs/mockups/billing-desk.html, port step 7b): every bill with Void and
//! Refund, who owes what by age (an insurance or company account pays here), and one day's money.

use super::bookings::day_text;
use super::settings::save;
use super::stock::get;
use crate::app::Ctx;
use crate::util::{ago, clock};
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Filter, FilterBar, Icon, initials, parse_rupees, rs};
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::json;

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Row {
    id: String,
    #[serde(default)]
    invoice_no: Option<String>,
    visit_date: String,
    source_module: String,
    status: String,
    #[serde(default)]
    patient_name: Option<String>,
    #[serde(default)]
    mrn: Option<String>,
    #[serde(default)]
    account_name: Option<String>,
    total: i64,
    amount_paid: i64,
    amount_refunded: i64,
    balance: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Bills {
    rows: Vec<Row>,
    billed: i64,
    received: i64,
    due: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Item {
    description: String,
    quantity: i64,
    unit_price: i64,
    discount: i64,
    tax_rate: i64,
    total: i64,
    #[serde(default)]
    doctor: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Payment {
    receipt_no: String,
    method_code: String,
    #[serde(default)]
    reference: Option<String>,
    amount: i64,
    refunded: i64,
    paid_at: i64,
    #[serde(default)]
    collected_by: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Refund {
    refund_no: String,
    method_code: String,
    amount: i64,
    reason: String,
    #[serde(default)]
    refunded_by: Option<String>,
    refunded_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Bill {
    #[serde(flatten)]
    row: Row,
    subtotal: i64,
    discount_total: i64,
    tax_total: i64,
    rounding: i64,
    #[serde(default)]
    void_reason: Option<String>,
    items: Vec<Item>,
    payments: Vec<Payment>,
    refunds: Vec<Refund>,
    refundable: i64,
    can_void: bool,
    #[serde(default)]
    approvals: Vec<Approval>,
    #[serde(default)]
    approval_above: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Approval {
    id: String,
    #[serde(default)]
    invoice_no: Option<String>,
    #[serde(default)]
    patient_name: Option<String>,
    amount: i64,
    method_code: String,
    reason: String,
    status: String,
    #[serde(default)]
    requested_by_name: Option<String>,
    requested_at: i64,
    #[serde(default)]
    decided_by_name: Option<String>,
    #[serde(default)]
    decision_note: Option<String>,
    #[serde(default)]
    refund_no: Option<String>,
}

fn approval_badge(status: &str) -> AnyView {
    let (tone, text) = match status {
        "pending" => ("warn", "Waiting"),
        "approved" => ("ok", "Approved"),
        "rejected" => ("bad", "Rejected"),
        "completed" => ("ok", "Given back"),
        _ => ("", "Withdrawn"),
    };
    view! { <Badge tone=tone>{text}</Badge> }.into_any()
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Owed {
    id: String,
    name: String,
    #[serde(default)]
    detail: Option<String>,
    bills: i64,
    ageing: [i64; 4],
    owed: i64,
    has_phone: bool,
    reminded_at: Option<i64>,
    reminded_today: bool,
    #[serde(default)]
    not_sent: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Outstanding {
    rows: Vec<Owed>,
    patients_total: i64,
    accounts_total: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct AccountBills {
    name: String,
    kind: String,
    credit_limit: i64,
    credit_days: i64,
    owed: i64,
    bills: Vec<Row>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Line {
    key: String,
    label: String,
    amount: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Collections {
    received: i64,
    refunded: i64,
    net: i64,
    billed: i64,
    bills: i64,
    cash_in_hand: i64,
    #[serde(default)]
    fees: i64,
    by_method: Vec<Line>,
    by_department: Vec<Line>,
    by_staff: Vec<Line>,
    refunds: Vec<Refund>,
}

pub(crate) fn role(roles: &[&str]) -> bool {
    expect_context::<Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.is(roles)))
}

pub(crate) fn today() -> String {
    day_of(js_sys::Date::now() as i64)
}

/// The day in the clinic's time (IST) of a moment.
pub(crate) fn day_of(ms: i64) -> String {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms as f64 + 19_800_000.0));
    format!("{:04}-{:02}-{:02}", d.get_utc_full_year(), d.get_utc_month() + 1, d.get_utc_date())
}

fn first_of_month() -> String {
    format!("{}-01", &today()[..7])
}

pub(crate) fn method_label(m: &str) -> &'static str {
    match m {
        "cash" => "Cash",
        "upi" => "UPI",
        "card" => "Card",
        "bank" => "Bank transfer",
        "online" => "Online",
        _ => "Other",
    }
}

fn module_label(m: &str) -> &'static str {
    match m {
        "reception" | "doctor" | "visit" => "Doctor",
        "laboratory" | "lab" => "Lab",
        "radiology" => "Scans",
        "pharmacy" => "Pharmacy",
        "booking" => "Booking",
        _ => "Billing desk",
    }
}

fn status_badge(r: &Row) -> AnyView {
    let (tone, text) = match r.status.as_str() {
        "void" => ("", "Void"),
        "refunded" => ("warn", "Refunded"),
        _ if r.balance > 0 && r.account_name.is_some() => ("warn", "Account owes"),
        _ if r.balance > 0 && r.amount_paid > 0 => ("warn", "Part paid"),
        _ if r.balance > 0 => ("bad", "Due"),
        _ if r.amount_refunded > 0 => ("ok", "Paid, part refunded"),
        _ => ("ok", "Paid"),
    };
    view! { <Badge tone=tone>{text}</Badge> }.into_any()
}

fn who(r: &Row) -> String {
    r.patient_name.clone().filter(|n| !n.is_empty()).or_else(|| r.account_name.clone()).unwrap_or_else(|| "Walk-in".into())
}

#[component]
pub fn BillsPage() -> impl IntoView {
    let tab = RwSignal::new("bills");
    view! {
        <div class="page">
            <div class="tabs" role="radiogroup" aria-label="Show">
                {[("bills", "Bills"), ("owed", "Owed"), ("collections", "Collections"), ("packages", "Packages"), ("approvals", "Approvals")]
                    .into_iter()
                    .filter(|(k, _)| *k != "approvals" || role(&["accountant"]))
                    .map(|(k, label)| view! {
                    <button class="tab" role="radio" aria-checked=move || (tab.get() == k).to_string() class:on=move || tab.get() == k on:click=move |_| tab.set(k)>{label}</button>
                }).collect_view()}
            </div>
            {move || match tab.get() {
                "owed" => view! { <OwedPart/> }.into_any(),
                "collections" => view! { <CollectionsPart/> }.into_any(),
                "packages" => view! { <super::packages::PackagesPart/> }.into_any(),
                "approvals" => view! { <ApprovalsPart/> }.into_any(),
                _ => view! { <BillsPart/> }.into_any(),
            }}
        </div>
    }
}

#[component]
fn BillsPart() -> impl IntoView {
    let search = RwSignal::new(String::new());
    let from = RwSignal::new(first_of_month());
    let to = RwSignal::new(today());
    let status = RwSignal::new(String::new());
    let data = RwSignal::new(None::<Bills>);
    let error = RwSignal::new(None::<String>);
    let open = RwSignal::new(None::<String>);
    let load = move || {
        let url = format!(
            "/billing/bills?q={}&from={}&to={}&status={}",
            crate::api::q(&search.get_untracked()),
            from.get_untracked(),
            to.get_untracked(),
            status.get_untracked()
        );
        get(url, data, error);
    };
    Effect::new(move |_| {
        status.track();
        open.set(None);
        from.track();
        to.track();
        load();
    });
    let reload = Callback::new(move |_| load());
    let statuses = Signal::derive(|| {
        [("", "All bills"), ("due", "Due"), ("paid", "Paid"), ("refunded", "Refunded"), ("void", "Void")].map(|(k, t)| (k.to_owned(), t.to_owned())).to_vec()
    });
    view! {
        <FilterBar filters=vec![Filter::choice("Status", status, statuses), Filter::day("From", from), Filter::day("To", to)]>
            <input class="input" type="search" placeholder="Bill no., MRN, name, phone or account" aria-label="Search bills"
                prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev)) on:keydown=move |ev| if ev.key() == "Enter" { load(); }/>
        </FilterBar>
        <ErrorNote error=error/>
        {move || data.get().map(|b| view! {
            <dl class="strip">
                <div><dt>"Bills"</dt><dd>{b.rows.len()}</dd></div>
                <div><dt>"Billed"</dt><dd class="num">{rs(b.billed)}</dd></div>
                <div><dt>"Received"</dt><dd class="num">{rs(b.received)}</dd></div>
                <div><dt>"Due"</dt><dd class="num" class:bad={b.due > 0}>{rs(b.due)}</dd></div>
            </dl>
        })}
        <div class="lab-split" style="--cols:minmax(180px,2fr) minmax(150px,1.3fr) minmax(90px,.8fr) minmax(90px,.8fr) minmax(120px,1.2fr) 110px 110px 150px;--cols-m:minmax(150px,2fr) 100px 100px 100px 130px" class:has-open=move || open.get().is_some()>
            <div class="panel lab-list">
                {move || match data.get() {
                    None => view! { <p class="section muted">"Loading…"</p> }.into_any(),
                    Some(b) if b.rows.is_empty() => view! { <Empty title="No bills" hint="Change the dates or the search."/> }.into_any(),
                    Some(b) => view! {
                        <div class="thead" aria-hidden="true"><span>"Patient"</span><span class="lg">"Bill no."</span><span>"Date"</span><span class="lg">"For"</span><span class="lg">"Billed to"</span><span class="end">"Total"</span><span class="end">"Due"</span><span>"Status"</span></div>
                        <div class="list" role="list">
                            {b.rows.into_iter().map(|r| {
                                let (id, id2) = (r.id.clone(), r.id.clone());
                                view! {
                                    <button class="li trow" role="listitem" class:sel=move || open.get().as_deref() == Some(id2.as_str()) on:click=move |_| open.set(Some(id.clone()))>
                                        <span class="who-cell grow"><span class="avatar" aria-hidden="true">{initials(&who(&r))}</span>
                                        <span class="grow">
                                            <strong>{who(&r)}</strong>
                                            <div class="sub side">{format!("{}, {}", day_text(&r.visit_date), module_label(&r.source_module))}</div>
                                            <div class="sub side mono">{r.invoice_no.clone().unwrap_or_default()}</div>
                                        </span></span>
                                        <span class="x mono lg">{r.invoice_no.clone().unwrap_or_default()}</span>
                                        <span class="x">{day_text(&r.visit_date)}</span>
                                        <span class="x lg">{module_label(&r.source_module)}</span>
                                        <span class="x lg">{r.account_name.clone().filter(|_| r.patient_name.is_some())}</span>
                                        <span class="pair"><b class="num end">{rs(r.total)}</b><span class="x end num">{(r.balance > 0 && r.status != "void").then(|| rs(r.balance))}</span>{status_badge(&r)}</span>
                                    </button>
                                }
                            }).collect_view()}
                        </div>
                    }.into_any(),
                }}
            </div>
            {move || open.get().map(|id| view! { <BillPanel id=id close=Callback::new(move |_| open.set(None)) reload=reload/> })}
        </div>
    }
}

/// The rest of a bill, or a part of it, paid at the desk.
#[component]
fn TakePayment(bill: String, due: i64, paid: Callback<()>) -> impl IntoView {
    let bill = StoredValue::new(bill);
    let form = RwSignal::new(json!({"amount": rs(due).replace('₹', ""), "method": "cash", "reference": ""}));
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let cash = Memo::new(move |_| form.with(|f| f["method"] == "cash"));
    let go = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let mut body = form.get_untracked();
        let Some(paise) = parse_rupees(body["amount"].as_str().unwrap_or_default()) else {
            error.set(Some("Give the amount".into()));
            return;
        };
        body["amount"] = json!(paise);
        save(format!("/billing/bills/{}/pay", bill.get_value()), body, busy, error, move |_| paid.run(()));
    };
    view! {
        <form class="section" on:submit=go>
            <h3>"Take payment"</h3>
            <div class="fields">
                {super::settings::text("Amount", form, "amount")}
                {super::settings::select("Paid by", form, "method", super::settings::opts(&[("cash", "Cash"), ("upi", "UPI"), ("card", "Card"), ("bank", "Bank transfer")]))}
                <Show when=move || !cash.get()>{super::settings::text("Reference no.", form, "reference")}</Show>
            </div>
            <ErrorNote error=error/>
            <div class="row-end"><button class="btn primary" disabled=move || busy.get()>"Take payment"</button></div>
        </form>
    }
}

#[component]
fn BillPanel(id: String, close: Callback<()>, reload: Callback<()>) -> impl IntoView {
    let id = StoredValue::new(id);
    let data = RwSignal::new(None::<Bill>);
    let error = RwSignal::new(None::<String>);
    let doing = RwSignal::new("");
    let busy = RwSignal::new(false);
    let printing = RwSignal::new(None::<super::prints::Paper>);
    let reason = RwSignal::new(String::new());
    let amount = RwSignal::new(String::new());
    let method = RwSignal::new("cash".to_string());
    let reference = RwSignal::new(String::new());
    let can_refund = role(&["billing_staff", "accountant"]);
    let load = move || get(format!("/billing/bills/{}", id.get_value()), data, error);
    Effect::new(move |_| {
        id.get_value();
        load();
    });
    let done = move |_| {
        doing.set("");
        reason.set(String::new());
        reference.set(String::new());
        load();
        reload.run(());
    };
    let can_approve = role(&["accountant"]);
    // Above the clinic's limit, someone who may not approve refunds asks for approval instead.
    let needs_ok = move || {
        let above = data.with(|b| b.as_ref().map(|b| b.approval_above).unwrap_or(0));
        !can_approve && above > 0 && parse_rupees(&amount.get()).is_some_and(|a| a > above)
    };
    let act = move |id: String, what: &'static str| save(format!("/billing/refund-approvals/{id}/{what}"), json!({}), busy, error, done);
    let go = move |_| match doing.get_untracked() {
        "void" => save(format!("/billing/bills/{}/void", id.get_value()), json!({"reason": reason.get_untracked()}), busy, error, done),
        _ => {
            let Some(paise) = parse_rupees(&amount.get_untracked()) else {
                error.set(Some("Give the amount to give back".into()));
                return;
            };
            let body = json!({"amount": paise, "method": method.get_untracked(), "reason": reason.get_untracked(), "reference": reference.get_untracked()});
            let path = if needs_ok() { "refund-approvals" } else { "refund" };
            save(format!("/billing/bills/{}/{path}", id.get_value()), body, busy, error, done);
        }
    };
    view! {
        <div class="panel lab-order bill-panel">
            <super::prints::Printing what=printing/>
            <button class="btn small ghost only-phone" on:click=move |_| close.run(())><Icon name="back"/>"All bills"</button>
            <ErrorNote error=error/>
            {move || data.get().map(|b| {
                let r = b.row.clone();
                let refundable = b.refundable;
                view! {
                    <div class="section">
                        <div class="spread">
                            <div>
                                <h2 class="mono">{r.invoice_no.clone().unwrap_or_default()}</h2>
                                <p class="muted">{format!("{}{}, {}, {}", who(&r), r.mrn.clone().map(|m| format!(", {m}")).unwrap_or_default(), day_text(&r.visit_date), module_label(&r.source_module))}</p>
                                {r.account_name.clone().filter(|_| r.patient_name.is_some()).map(|a| view! { <p class="muted">{format!("Billed to {a}")}</p> })}
                            </div>
                            {status_badge(&r)}
                        </div>
                        {b.void_reason.clone().map(|v| view! { <p class="note-bad">{format!("Void: {v}")}</p> })}
                    </div>
                    <div class="section">
                        <div class="table-wrap"><table class="grid">
                            <tbody>
                                {b.items.into_iter().map(|i| view! {
                                    <tr>
                                        <td>{i.description.clone()}{i.doctor.clone().map(|d| view! { <div class="sub">{d}</div> })}</td>
                                        <td class="num hide-sm">{format!("{} × {}", i.quantity, rs(i.unit_price))}</td>
                                        <td class="num hide-sm">{(i.tax_rate > 0).then(|| format!("GST {}%", i.tax_rate))}</td>
                                        <td class="num">{rs(i.total)}{(i.discount > 0).then(|| view! { <div class="sub">{format!("less {}", rs(i.discount))}</div> })}</td>
                                    </tr>
                                }).collect_view()}
                                {(b.discount_total > 0).then(|| view! { <tr><td colspan="3" class="hide-sm">"Discount"</td><td class="num">{format!("− {}", rs(b.discount_total))}</td></tr> })}
                                <tr class="total-row"><td colspan="3"><b>"Total"</b><span class="muted small">{format!(", GST {} included, before tax {}", rs(b.tax_total), rs(b.subtotal))}</span></td><td class="num"><b>{rs(r.total)}</b></td></tr>
                                {(r.balance > 0).then(|| view! { <tr><td colspan="3"><b>"Still due"</b></td><td class="num"><b class="bad">{rs(r.balance)}</b></td></tr> })}
                            </tbody>
                        </table></div>
                        {(b.rounding != 0).then(|| view! { <p class="muted small">{format!("Rounded by {}", rs(b.rounding))}</p> })}
                    </div>
                    <div class="section">
                        <h3>"Payments"</h3>
                        {if b.payments.is_empty() {
                            view! { <p class="muted">"Nothing paid yet."</p> }.into_any()
                        } else {
                            view! {
                                <ul class="moves">
                                    {b.payments.into_iter().map(|p| view! {
                                        <li><span class="grow"><b class="mono">{p.receipt_no.clone()}</b>
                                            <div class="sub">{format!("{}{}, {}{}", method_label(&p.method_code), p.reference.clone().map(|r| format!(", ref {r}")).unwrap_or_default(),
                                                ago(p.paid_at), p.collected_by.clone().map(|u| format!(", {u}")).unwrap_or_default())}</div></span>
                                            <span class="bill-side"><b class="mono">{rs(p.amount)}</b>{(p.refunded > 0).then(|| view! { <span class="sub">{format!("{} given back", rs(p.refunded))}</span> })}</span></li>
                                    }).collect_view()}
                                </ul>
                            }.into_any()
                        }}
                        {(!b.refunds.is_empty()).then(|| view! {
                            <h3>"Given back"</h3>
                            <ul class="moves">
                                {b.refunds.clone().into_iter().map(|f| view! {
                                    <li><span class="grow"><b class="mono">{f.refund_no.clone()}</b>
                                        <div class="sub">{format!("{}, {}, {}{}", method_label(&f.method_code), f.reason, ago(f.refunded_at), f.refunded_by.clone().map(|u| format!(", {u}")).unwrap_or_default())}</div></span>
                                        <b class="mono neg">{format!("− {}", rs(f.amount))}</b></li>
                                }).collect_view()}
                            </ul>
                        })}
                    </div>
                    {(r.balance > 0 && r.account_name.is_none()).then(|| view! { <TakePayment bill=r.id.clone() due=r.balance paid=Callback::new(move |_| { load(); reload.run(()); })/> })}
                    {(r.balance > 0 && r.account_name.is_none()).then(|| view! { <super::pay_online::PayOnline bill=r.id.clone() paid=Callback::new(move |_| { load(); reload.run(()); })/> })}
                    {(!b.approvals.is_empty()).then(|| view! {
                        <div class="section">
                            <h3>"Refund requests"</h3>
                            <ul class="moves">
                                {b.approvals.clone().into_iter().map(|ap| {
                                    let (id1, id2) = (ap.id.clone(), ap.id.clone());
                                    let st = ap.status.clone();
                                    view! {
                                        <li><span class="grow"><b class="mono">{format!("{}, {}", rs(ap.amount), method_label(&ap.method_code))}</b>
                                            <div class="sub">{format!("{}, asked by {} {}{}{}", ap.reason, ap.requested_by_name.clone().unwrap_or_default(), ago(ap.requested_at),
                                                ap.decided_by_name.clone().map(|d| format!(", {} by {d}", if st == "rejected" { "rejected" } else { "approved" })).unwrap_or_default(),
                                                ap.decision_note.clone().map(|n| format!(", {n}")).unwrap_or_default())}</div></span>
                                            <span class="row-end">
                                                {approval_badge(&st)}
                                                {(can_refund && st == "approved").then(|| view! { <button class="btn primary small" disabled=move || busy.get() on:click=move |_| act(id1.clone(), "complete")>"Give back"</button> })}
                                                {(can_refund && (st == "pending" || st == "approved")).then(|| view! { <button class="btn small" disabled=move || busy.get() on:click=move |_| act(id2.clone(), "cancel")>"Withdraw"</button> })}
                                            </span></li>
                                    }
                                }).collect_view()}
                            </ul>
                        </div>
                    })}
                    <Show when=move || doing.get().is_empty()>
                        <div class="section row-end">
                            <button class="btn" on:click={ let id = r.id.clone(); move |_| super::prints::print_bill(id.clone(), printing, error) }>"Print bill"</button>
                            {(can_refund && b.can_void).then(|| view! { <button class="btn" on:click=move |_| doing.set("void")>"Void…"</button> })}
                            {(can_refund && refundable > 0).then(|| view! {
                                <button class="btn" on:click=move |_| { amount.set(rs(refundable).replace('₹', "")); doing.set("refund"); }>"Refund…"</button>
                            })}
                        </div>
                    </Show>
                    <Show when=move || !doing.get().is_empty()>
                        <div class="section"><div class="correct">
                            <h3>{move || if doing.get() == "void" { "Void this bill" } else { "Give money back" }}</h3>
                            <Show when=move || doing.get() == "refund">
                                <div class="fields">
                                    <div class="field"><label for="rf-amt">{format!("Amount (up to {})", rs(refundable))}</label>
                                        <input id="rf-amt" class="input" inputmode="decimal" prop:value=move || amount.get() on:input=move |ev| amount.set(event_target_value(&ev))/></div>
                                    <div class="field"><label for="rf-how">"Given back by"</label>
                                        <select id="rf-how" class="input" on:change=move |ev| method.set(event_target_value(&ev))>
                                            <option value="cash">"Cash"</option><option value="upi">"UPI"</option><option value="card">"Card"</option><option value="bank">"Bank transfer"</option><option value="online">"Online (refunded in Razorpay)"</option>
                                        </select></div>
                                    <div class="field"><label for="rf-ref">"Reference"</label>
                                        <input id="rf-ref" class="input" autocomplete="off" prop:value=move || reference.get() on:input=move |ev| reference.set(event_target_value(&ev))/></div>
                                </div>
                            </Show>
                            <div class="field"><label for="rf-why">"Why"</label>
                                <input id="rf-why" class="input" autocomplete="off" placeholder=move || if doing.get() == "void" { "e.g. Billed twice" } else { "e.g. Test not done" }
                                    prop:value=move || reason.get() on:input=move |ev| reason.set(event_target_value(&ev))/></div>
                            <Show when=needs_ok>
                                <p class="muted small">{move || format!("Refunds above {} need approval from the accountant.", rs(data.with(|b| b.as_ref().map(|b| b.approval_above).unwrap_or(0))))}</p>
                            </Show>
                            <div class="row-end">
                                <button class="btn" on:click=move |_| doing.set("")>"Cancel"</button>
                                <button class="btn primary" disabled=move || busy.get() on:click=go>{move || if doing.get() == "void" { "Void bill" } else if needs_ok() { "Ask for approval" } else { "Give back" }}</button>
                            </div>
                        </div></div>
                    </Show>
                }
            })}
        </div>
    }
}

#[component]
fn OwedPart() -> impl IntoView {
    let kind = RwSignal::new("accounts");
    let data = RwSignal::new(None::<Outstanding>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let open = RwSignal::new(None::<String>);
    let choosing = RwSignal::new(false);
    let keeps = role(&["accountant"]);
    let load = move || get(format!("/billing/outstanding?kind={}", kind.get_untracked()), data, error);
    Effect::new(move |_| {
        kind.track();
        load();
    });
    let totals = move || data.get().map(|d| (d.patients_total, d.accounts_total)).unwrap_or_default();
    view! {
        <ErrorNote error=error/>
        <div class="chips" role="radiogroup" aria-label="Who owes">
            <button class="chip" role="radio" aria-checked=move || (kind.get() == "accounts").to_string() class:on=move || kind.get() == "accounts"
                on:click=move |_| { open.set(None); kind.set("accounts"); }>{move || format!("Insurance and companies {}", rs(totals().1))}</button>
            <button class="chip" role="radio" aria-checked=move || (kind.get() == "patients").to_string() class:on=move || kind.get() == "patients"
                on:click=move |_| { open.set(None); kind.set("patients"); }>{move || format!("Patients {}", rs(totals().0))}</button>
            {keeps.then(|| view! { <button class="btn small" on:click=move |_| choosing.set(true)>"Insurance and company list"</button> })}
        </div>
        <Show when=move || choosing.get()><AccountList on_close=Callback::new(move |()| { choosing.set(false); load(); })/></Show>
        <div class="lab-split" class:has-open=move || open.get().is_some()
            style=move || if kind.get() == "accounts" { "--cols:minmax(180px,2fr) 110px 70px repeat(4,minmax(90px,1fr)) 120px;--cols-m:minmax(180px,2fr) 100px 60px 120px" } else { "--cols:minmax(180px,2fr) 70px repeat(4,minmax(80px,1fr)) 110px minmax(130px,1.2fr) 100px;--cols-m:minmax(180px,2fr) 60px 110px 120px 100px" }>
            <div class="panel lab-list">
                {move || match data.get() {
                    None => view! { <p class="section muted">"Loading…"</p> }.into_any(),
                    Some(d) if d.rows.is_empty() => view! { <Empty title=if kind.get_untracked() == "accounts" { "No insurance or company owes anything" } else { "No patient owes anything" }/> }.into_any(),
                    Some(d) => view! {
                        <div class="thead" aria-hidden="true">
                            {if kind.get_untracked() == "accounts" {
                                view! { <span>"Name"</span><span>"Type"</span><span class="end">"Bills"</span><span class="end lg">"0–30 days"</span><span class="end lg">"31–60 days"</span><span class="end lg">"61–90 days"</span><span class="end lg">"Over 90 days"</span><span class="end">"Owes"</span> }.into_any()
                            } else {
                                view! { <span>"Patient"</span><span class="end">"Bills"</span><span class="end lg">"0–30 days"</span><span class="end lg">"31–60 days"</span><span class="end lg">"61–90 days"</span><span class="end lg">"Over 90 days"</span><span class="end">"Owes"</span><span>"Last reminder"</span><span></span> }.into_any()
                            }}
                        </div>
                        <div class="list" role="list">
                            {d.rows.into_iter().map(|o| {
                                let (id, id2) = (o.id.clone(), o.id.clone());
                                let accounts = kind.get_untracked() == "accounts";
                                let ages: Vec<String> = ["0–30 d", "31–60 d", "61–90 d", "90+ d"].iter().zip(o.ageing).filter(|(_, v)| *v > 0).map(|(k, v)| format!("{k} {}", rs(v))).collect();
                                let aged = o.ageing.into_iter().map(|v| view! { <span class="x end num lg">{if v > 0 { rs(v) } else { "—".into() }}</span> }).collect_view();
                                let bills = format!("{} bill{}", o.bills, if o.bills == 1 { "" } else { "s" });
                                if !accounts {
                                    let reminded = o.reminded_at.map(|at| if o.reminded_today { "Today".to_owned() } else { day_text(&day_of(at)) });
                                    return view! {
                                        <div class="li trow" role="listitem">
                                            <span class="grow">
                                                <strong>{o.name.clone()}</strong>
                                                <div class="sub">{o.detail.clone().unwrap_or_default()}</div>
                                                <div class="sub side">{format!("{bills}, {}", ages.join(", "))}</div>
                                                {reminded.clone().map(|d| view! { <div class="sub side">{format!("Last reminder: {d}")}</div> })}
                                                {o.not_sent.clone().map(|why| view! { <div class="sub late">{format!("Reminder not sent: {why}")}</div> })}
                                            </span>
                                            <span class="x end num">{o.bills}</span>
                                            {aged}
                                            <b class="num end">{rs(o.owed)}</b>
                                            <span class="x">{reminded.unwrap_or_else(|| "Not yet".into())}</span>
                                            {if o.has_phone {
                                                view! { <button class="btn small" disabled=move || o.reminded_today || busy.get() aria-label=format!("Remind {}", o.name)
                                                    on:click=move |_| save(format!("/billing/outstanding/{id}/remind"), json!({}), busy, error, move |_| load())>"Remind"</button> }.into_any()
                                            } else {
                                                view! { <span class="sub">"No phone"</span> }.into_any()
                                            }}
                                        </div>
                                    }.into_any();
                                }
                                view! {
                                    <button class="li trow" role="listitem" class:sel=move || open.get().as_deref() == Some(id2.as_str())
                                        on:click=move |_| open.set(Some(id.clone()))>
                                        <span class="grow">
                                            <strong>{o.name.clone()}</strong>
                                            <div class="sub side">{format!("{}{bills}", o.detail.clone().map(|d| format!("{}, ", kind_word(&d))).unwrap_or_default())}</div>
                                        </span>
                                        <span class="x">{o.detail.clone().map(|d| kind_word(&d))}</span>
                                        <span class="x end num">{o.bills}</span>
                                        {aged}
                                        <b class="num end">{rs(o.owed)}</b>
                                    </button>
                                }.into_any()
                            }).collect_view()}
                        </div>
                    }.into_any(),
                }}
                <Show when=move || kind.get() == "patients">
                    <p class="section muted small">"Remind sends a WhatsApp message with the amount, once a day at most. Dues are collected at the Billing counter (earlier dues)."</p>
                </Show>
            </div>
            {move || open.get().map(|id| view! { <AccountPanel id=id close=Callback::new(move |_| open.set(None)) reload=Callback::new(move |_| load())/> })}
        </div>
    }
}

/// Whom bills can be sent to instead of the patient: add one, or change one.
#[component]
fn AccountList(on_close: Callback<()>) -> impl IntoView {
    use super::settings::{Sheet, opts, select, text, text_with, tick};
    let list = RwSignal::new(None::<Vec<crate::model::CreditAccount>>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let form = RwSignal::new(serde_json::Value::Null);
    // Some(None): a new one.
    let editing = RwSignal::new(None::<Option<String>>);
    let load = move || get("/billing/accounts/all".into(), list, error);
    load();
    let start = move |id: Option<String>| {
        error.set(None);
        let Some(i) = id else {
            form.set(json!({"type": "insurance", "credit_days": "30", "limit": "", "is_active": true}));
            editing.set(Some(None));
            return;
        };
        leptos::task::spawn_local(async move {
            match crate::api::get::<crate::api::Data<serde_json::Value>>(&format!("/billing/accounts/{i}/details")).await {
                Ok(d) => {
                    let mut v = d.data;
                    let limit = v["credit_limit"].as_i64().unwrap_or(0);
                    v["limit"] = json!(if limit > 0 { rs(limit).replace(['₹', ','], "") } else { String::new() });
                    v["is_active"] = json!(v["is_active"].as_i64() == Some(1));
                    form.set(v);
                    editing.set(Some(Some(i)));
                }
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let go = move |_| {
        let mut v = form.get_untracked();
        let limit = super::settings::get_str(form, "limit");
        let limit = if limit.trim().is_empty() { Some(0) } else { parse_rupees(&limit) };
        let days = super::settings::get_str(form, "credit_days").trim().parse::<i64>().ok();
        let (Some(limit), Some(days)) = (limit, days) else {
            error.set(Some("Give the days to pay, and the limit in rupees or leave it empty".into()));
            return;
        };
        v["credit_limit"] = json!(limit);
        v["credit_days"] = json!(days);
        v["is_active"] = json!(i64::from(v["is_active"].as_bool().unwrap_or(true)));
        let path = editing.get_untracked().flatten().map(|i| format!("/billing/accounts/{i}/details")).unwrap_or_else(|| "/billing/accounts".into());
        save(path, v, busy, error, move |_| {
            editing.set(None);
            load();
        });
    };
    view! {
        <Sheet title="Insurance and companies" on_close=on_close>
            <div class="sheet-body">
                <ErrorNote error=error/>
                <Show when=move || editing.get().is_some() fallback=move || view! {
                    {move || match list.get() {
                        None => super::settings::loading(),
                        Some(l) if l.is_empty() => view! { <Empty title="None yet" hint="Add an insurance or a company, then choose it under Bill to at the billing counter."/> }.into_any(),
                        Some(l) => view! { <div class="list">{l.into_iter().map(|a| {
                            let id = a.id.clone();
                            view! { <button class="li" on:click=move |_| start(Some(id.clone()))><span class="grow"><strong>{a.name.clone()}</strong><div class="sub">{kind_word(&a.kind)}</div></span>
                                {(a.is_active == 0).then(|| view! { <Badge tone="">"Not in use"</Badge> })}</button> }
                        }).collect_view()}</div> }.into_any(),
                    }}
                }>
                    {text("Name", form, "name")}
                    {select("Kind", form, "type", opts(&[("insurance", "Insurance"), ("corporate", "Company")]))}
                    <div class="fields">
                        {text("Contact person", form, "contact_name")}
                        {text("Phone", form, "phone")}
                        {text("Email", form, "email")}
                        {text("GSTIN", form, "gstin")}
                    </div>
                    {text("Address", form, "address")}
                    <div class="fields">
                        {text("Days to pay", form, "credit_days")}
                        {text_with("Limit (₹)", form, "limit", "text", "Empty: no limit", Signal::derive(|| false))}
                    </div>
                    {tick("In use", form, "is_active")}
                </Show>
            </div>
            <div class="sheet-foot">
                <Show when=move || editing.get().is_some() fallback=move || view! { <button class="btn primary" on:click=move |_| start(None)><Icon name="plus"/>"Add"</button> }>
                    <button class="btn" on:click=move |_| editing.set(None)>"Cancel"</button>
                    <button class="btn primary" disabled=move || busy.get() on:click=go>"Save"</button>
                </Show>
            </div>
        </Sheet>
    }
}

fn kind_word(d: &str) -> String {
    match d {
        "insurance" => "Insurance".into(),
        "corporate" => "Company".into(),
        other => other.into(),
    }
}

#[component]
fn AccountPanel(id: String, close: Callback<()>, reload: Callback<()>) -> impl IntoView {
    let id = StoredValue::new(id);
    let data = RwSignal::new(None::<AccountBills>);
    let error = RwSignal::new(None::<String>);
    let paying = RwSignal::new(false);
    let amount = RwSignal::new(String::new());
    let method = RwSignal::new("bank".to_string());
    let reference = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let done = RwSignal::new(None::<String>);
    let can_settle = role(&["billing_staff", "accountant"]);
    let load = move || get(format!("/billing/accounts/{}", id.get_value()), data, error);
    Effect::new(move |_| {
        id.get_value();
        load();
    });
    let pay = move |_| {
        let Some(paise) = parse_rupees(&amount.get_untracked()) else {
            error.set(Some("Give the amount received".into()));
            return;
        };
        let body = json!({"method": method.get_untracked(), "amount": paise, "reference": reference.get_untracked()});
        save(format!("/billing/accounts/{}/settle", id.get_value()), body, busy, error, move |v| {
            done.set(v["receipt_no"].as_str().map(String::from));
            paying.set(false);
            reference.set(String::new());
            load();
            reload.run(());
        });
    };
    view! {
        <div class="panel lab-order">
            <button class="btn small ghost only-phone" on:click=move |_| close.run(())><Icon name="back"/>"Everyone"</button>
            <ErrorNote error=error/>
            {move || data.get().map(|a| {
                let owed = a.owed;
                view! {
                    <div class="section">
                        <div class="spread">
                            <div><h2>{a.name.clone()}</h2>
                                <p class="muted">{format!("{}, {} days credit{}", kind_word(&a.kind), a.credit_days,
                                    if a.credit_limit > 0 { format!(", limit {}", rs(a.credit_limit)) } else { String::new() })}</p></div>
                            <div class="stock-big"><b>{rs(owed)}</b><span>"owed"</span></div>
                        </div>
                        {move || done.get().map(|r| view! { <p class="note-ok"><Icon name="check"/>{format!(" Recorded, receipt {r}")}</p> })}
                        {(can_settle && owed > 0 && !paying.get()).then(|| view! {
                            <div class="row-end"><button class="btn primary" on:click=move |_| { amount.set(rs(owed).replace('₹', "")); done.set(None); paying.set(true); }>"Record payment"</button></div>
                        })}
                    </div>
                    <Show when=move || paying.get()>
                        <div class="section"><div class="correct">
                            <h3>"Payment from the account"</h3>
                            <div class="fields">
                                <div class="field"><label for="ac-amt">"Amount"</label>
                                    <input id="ac-amt" class="input" inputmode="decimal" prop:value=move || amount.get() on:input=move |ev| amount.set(event_target_value(&ev))/></div>
                                <div class="field"><label for="ac-how">"Paid by"</label>
                                    <select id="ac-how" class="input" on:change=move |ev| method.set(event_target_value(&ev))>
                                        <option value="bank" selected=true>"Bank transfer"</option><option value="upi">"UPI"</option><option value="cash">"Cash"</option><option value="card">"Card"</option>
                                    </select></div>
                                <div class="field"><label for="ac-ref">"Reference"</label>
                                    <input id="ac-ref" class="input" autocomplete="off" placeholder="NEFT / UTR no." prop:value=move || reference.get() on:input=move |ev| reference.set(event_target_value(&ev))/></div>
                            </div>
                            <p class="muted small">"Settles the oldest bills first."</p>
                            <div class="row-end">
                                <button class="btn" on:click=move |_| paying.set(false)>"Cancel"</button>
                                <button class="btn primary" disabled=move || busy.get() on:click=pay>"Record payment"</button>
                            </div>
                        </div></div>
                    </Show>
                    <div class="section">
                        <h3>"Unpaid bills"</h3>
                        {if a.bills.is_empty() {
                            view! { <p class="muted">"None."</p> }.into_any()
                        } else {
                            view! {
                                <div class="table-wrap"><table class="grid">
                                    <thead><tr><th>"Bill"</th><th>"Patient"</th><th class="num">"Total"</th><th class="num">"Owed"</th></tr></thead>
                                    <tbody>
                                        {a.bills.into_iter().map(|b| view! {
                                            <tr><td><span class="mono">{b.invoice_no.clone().unwrap_or_default()}</span><div class="sub">{format!("{}, {}", day_text(&b.visit_date), module_label(&b.source_module))}</div></td>
                                                <td>{b.patient_name.clone().unwrap_or_default()}</td><td class="num">{rs(b.total)}</td><td class="num">{rs(b.balance)}</td></tr>
                                        }).collect_view()}
                                    </tbody>
                                </table></div>
                            }.into_any()
                        }}
                    </div>
                }
            })}
        </div>
    }
}

#[component]
fn CollectionsPart() -> impl IntoView {
    let day = RwSignal::new(today());
    let data = RwSignal::new(None::<Collections>);
    let error = RwSignal::new(None::<String>);
    Effect::new(move |_| get(format!("/billing/collections?day={}", day.get()), data, error));
    let block = |title: &'static str, lines: Vec<Line>| {
        view! {
            <div class="panel">
                <div class="section"><h3>{title}</h3></div>
                {if lines.is_empty() {
                    view! { <p class="section muted">"Nothing."</p> }.into_any()
                } else {
                    lines.into_iter().map(|l| view! { <div class="li" data-key=l.key.clone()><span class="grow">{l.label.clone()}</span><b class="mono">{rs(l.amount)}</b></div> }).collect_view().into_any()
                }}
            </div>
        }
    };
    view! {
        <div class="bill-filters">
            <label class="inline-field">"Day"<input class="input" type="date" prop:value=move || day.get() on:change=move |ev| day.set(event_target_value(&ev))/></label>
            <span class="muted">{move || day_text(&day.get())}</span>
            <button class="btn" on:click=|_| { let _ = web_sys::window().map(|w| w.print()); }>"Print"</button>
        </div>
        <ErrorNote error=error/>
        {move || data.get().map(|c| view! {
            <dl class="strip">
                <div><dt>{format!("Billed on {} bill{}", c.bills, if c.bills == 1 { "" } else { "s" })}</dt><dd class="num">{rs(c.billed)}</dd></div>
                <div><dt>"Received"</dt><dd class="num">{rs(c.received)}</dd></div>
                <div><dt>"Given back"</dt><dd class="num">{rs(c.refunded)}</dd></div>
                <div><dt>"Received, less given back"</dt><dd class="num">{rs(c.net)}</dd></div>
                {(c.fees > 0).then(|| view! { <div><dt>"Kept by the bank and Razorpay"</dt><dd class="num">{rs(c.fees)}</dd></div> })}
                <div><dt>"Cash in hand"</dt><dd class="num">{rs(c.cash_in_hand)}</dd></div>
            </dl>
            <div class="collect-grid">
                {block("By method", c.by_method.clone())}
                {block("By department", c.by_department.clone())}
                {block("By staff", c.by_staff.clone())}
            </div>
            {(!c.refunds.is_empty()).then(|| view! {
                <div class="panel">
                    <div class="section"><h3>"Given back"</h3></div>
                    {c.refunds.clone().into_iter().map(|f| view! {
                        <div class="li"><span class="grow"><b class="mono">{f.refund_no.clone()}</b>
                            <div class="sub">{format!("{}, {}, {}{}", method_label(&f.method_code), f.reason, clock(f.refunded_at), f.refunded_by.clone().map(|u| format!(", {u}")).unwrap_or_default())}</div></span>
                            <b class="mono neg">{format!("− {}", rs(f.amount))}</b></div>
                    }).collect_view()}
                </div>
            })}
        })}
    }
}

#[component]
fn ApprovalsPart() -> impl IntoView {
    let data = RwSignal::new(None::<Vec<Approval>>);
    let limit = RwSignal::new(None::<serde_json::Value>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let rejecting = RwSignal::new(None::<String>);
    let note = RwSignal::new(String::new());
    let new_limit = RwSignal::new(String::new());
    let admin = expect_context::<Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.is_admin()));
    let load = move || {
        get("/billing/refund-approvals".into(), data, error);
        get("/billing/refund-approvals/limit".into(), limit, error);
    };
    load();
    let decide = move |id: String, approve: bool| {
        let body = json!({"approve": approve, "note": if approve { None } else { Some(note.get_untracked()) }});
        save(format!("/billing/refund-approvals/{id}/decide"), body, busy, error, move |_| {
            rejecting.set(None);
            note.set(String::new());
            load();
        });
    };
    let above = move || limit.get().and_then(|v| v["above"].as_i64()).unwrap_or(0);
    let set_limit = move |_| {
        let paise = parse_rupees(&new_limit.get_untracked()).unwrap_or(0);
        save("/billing/refund-approvals/limit".into(), json!({"above": paise}), busy, error, move |_| {
            new_limit.set(String::new());
            load();
        });
    };
    view! {
        <ErrorNote error=error/>
        <div class="panel section">
            <p>{move || if above() > 0 { format!("Refunds above {} need approval.", rs(above())) } else { "Any refund can be given back without approval.".to_string() }}</p>
            {admin.then(|| view! {
                <div class="bill-filters">
                    <label class="inline-field">"Approval needed above"<input class="input" inputmode="decimal" placeholder="₹ (0 = never)"
                        prop:value=move || new_limit.get() on:input=move |ev| new_limit.set(event_target_value(&ev))/></label>
                    <button class="btn" disabled=move || busy.get() on:click=set_limit>"Save"</button>
                </div>
            })}
        </div>
        {move || match data.get() {
            None => view! { <p class="muted">"Loading…"</p> }.into_any(),
            Some(v) if v.is_empty() => view! { <Empty title="No refund requests"/> }.into_any(),
            Some(v) => view! {
                <div class="panel">
                    {v.into_iter().map(|ap| {
                        let (a, r, r2) = (ap.id.clone(), ap.id.clone(), ap.id.clone());
                        let pending = ap.status == "pending";
                        view! {
                            <div class="li approval">
                                <span class="grow"><strong>{format!("{}, {}", rs(ap.amount), ap.patient_name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| "Walk-in".into()))}</strong>
                                    <div class="sub">{format!("{}, {}, {}, asked by {} {}", ap.invoice_no.clone().unwrap_or_default(), method_label(&ap.method_code), ap.reason,
                                        ap.requested_by_name.clone().unwrap_or_default(), ago(ap.requested_at))}</div>
                                    {(!pending).then(|| view! { <div class="sub">{format!("{}{}{}", ap.decided_by_name.clone().map(|d| format!("Decided by {d}")).unwrap_or_default(),
                                        ap.decision_note.clone().map(|n| format!(", {n}")).unwrap_or_default(), ap.refund_no.clone().map(|n| format!(", given back {n}")).unwrap_or_default())}</div> })}
                                    <Show when=move || rejecting.get().as_deref() == Some(r2.as_str())>
                                        <div class="bill-filters reject-row">
                                            <input class="input grow" aria-label="Why it is rejected" placeholder="Why it is rejected" prop:value=move || note.get() on:input=move |ev| note.set(event_target_value(&ev))/>
                                            <button class="btn danger" disabled=move || busy.get() on:click={ let r = r.clone(); move |_| decide(r.clone(), false) }>"Reject"</button>
                                        </div>
                                    </Show>
                                </span>
                                {if pending {
                                    view! { <span class="row-end">
                                        <button class="btn" on:click={ let id = ap.id.clone(); move |_| rejecting.set(Some(id.clone())) }>"Reject…"</button>
                                        <button class="btn primary" disabled=move || busy.get() on:click=move |_| decide(a.clone(), true)>"Approve"</button>
                                    </span> }.into_any()
                                } else {
                                    approval_badge(&ap.status)
                                }}
                            </div>
                        }
                    }).collect_view()}
                </div>
            }.into_any(),
        }}
    }
}
