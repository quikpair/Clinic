//! Reception billing counter (docs/mockups/reception-billing.html): "Ready to bill" on the left with a doctor
//! filter; the bill on the right with Bill to (Patient / Insurance / Company), earlier due, and Pay.

use super::prints::{self, Paper, Printing};
use crate::api::{self, Data};
use crate::app::Ctx;
use crate::model::{CreditAccount, InvoiceOut, Patient, ReadyCard, Service};
use crate::util::ago;
use clinicflow_domain::Paise;
use clinicflow_domain::billing::{Line, split_price, totals};
use clinicflow_ui_kit::{Badge, Chips, Empty, ErrorNote, Icon, Pick, Stepper, parse_rupees, rs};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::json;

/// A health package as the counter offers it (port step 7d).
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(crate) struct Package {
    pub id: String,
    pub name: String,
    pub price: i64,
    pub items: Vec<PackageItem>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(crate) struct PackageItem {
    pub service_id: String,
    pub name: String,
    pub list_price: i64,
    pub tax_rate: i64,
    pub quantity: i64,
}

#[derive(Clone, Debug, PartialEq)]
struct BillLine {
    charge_id: Option<String>,
    service_id: Option<String>,
    /// Lines of a health package go together; the server prices them the same way.
    package_id: Option<String>,
    name: String,
    price: i64,
    gst_pct: i64,
    qty: i64,
    include: bool,
}

fn reason_tag(r: &str) -> (&'static str, &'static str) {
    match r {
        "doctor_finished" => ("ok", "Doctor done"),
        "pay_before_tests" => ("info", "Pay before tests"),
        "pay_before_check_in" => ("warn", "Pay first"),
        "earlier_due" => ("bad", "Earlier due"),
        _ => ("", "Ready"),
    }
}

#[component]
pub fn Billing() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let cards = RwSignal::new(Vec::<ReadyCard>::new());
    let services = RwSignal::new(Vec::<Service>::new());
    let packages = RwSignal::new(Vec::<Package>::new());
    let accounts = RwSignal::new(Vec::<CreditAccount>::new());
    let doctor = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let card = RwSignal::new(None::<ReadyCard>);
    let done = RwSignal::new(None::<InvoiceOut>);
    let finding = RwSignal::new(false);
    let today = super::bills::day_of(js_sys::Date::now() as i64);

    let load = move || {
        spawn_local(async move {
            match api::get::<Data<Vec<ReadyCard>>>("/billing/ready").await {
                Ok(r) => cards.set(r.data),
                Err(e) => {
                    ctx.check(&e);
                    error.set(Some(e));
                }
            }
        })
    };
    load();
    spawn_local(async move {
        if let Ok(s) = api::get::<Data<Vec<Service>>>("/billing/services").await {
            services.set(s.data);
        }
        if let Ok(p) = api::get::<Data<Vec<Package>>>("/billing/packages").await {
            packages.set(p.data);
        }
        if let Ok(a) = api::get::<Data<Vec<CreditAccount>>>("/billing/accounts").await {
            accounts.set(a.data);
        }
    });

    let doctor_options = Signal::derive(move || {
        let mut opts = vec![(String::new(), "All doctors".to_owned())];
        for c in cards.get() {
            if let (Some(id), Some(name)) = (c.practitioner_id, c.practitioner_name)
                && !opts.iter().any(|(s, _)| *s == id)
            {
                opts.push((id, name));
            }
        }
        opts
    });
    let shown = move || {
        let d = doctor.get();
        cards.get().into_iter().filter(|c| d.is_empty() || c.practitioner_id.as_deref() == Some(d.as_str())).collect::<Vec<_>>()
    };

    view! {
        <div class="counter" class:picked=move || card.get().is_some() || done.get().is_some()>
            <section class="pane-list" aria-label="Ready to bill">
                <div class="pane-head">
                    <div class="spread"><div class="row"><h2>"Ready to bill"</h2><span class="count">{move || shown().len()}</span></div>
                        <button class="btn small" on:click=move |_| finding.set(true)><Icon name="plus"/>"New bill"</button></div>
                    <Pick options=doctor_options selected=doctor label="Doctor"/>
                    <ErrorNote error=error/>
                </div>
                <div class="list">
                    {move || {
                        let list = shown();
                        if list.is_empty() {
                            return view! { <Empty title="Nobody waiting to pay" hint="Patients appear here when the doctor finishes or a test must be paid first."/> }.into_any();
                        }
                        list.into_iter().map(|c| {
                            let c2 = c.clone();
                            let id = c.encounter_id.clone();
                            let earlier = (!c.visit_date.is_empty() && c.visit_date != today).then(|| format!("Visit of {}", super::bookings::day_text(&c.visit_date)));
                            view! {
                                <button class="li conv" class:on=move || card.get().is_some_and(|x| x.encounter_id == id) on:click=move |_| { done.set(None); card.set(Some(c2.clone())); }>
                                    <span class="token">{c.token.clone().unwrap_or_else(|| "—".into())}</span>
                                    <div class="grow">
                                        <div class="spread"><strong class="clip">{c.patient_name.clone()}</strong><span class="sub">{ago(c.since)}</span></div>
                                        <div class="sub clip">{c.practitioner_name.clone().unwrap_or_default()}</div>
                                        <div class="tags">
                                            {earlier.map(|e| view! { <Badge tone="warn">{e}</Badge> })}
                                            {c.reasons.iter().map(|r| { let (t, s) = reason_tag(r); view! { <Badge tone=t>{s}</Badge> } }).collect_view()}
                                        </div>
                                    </div>
                                </button>
                            }
                        }).collect_view().into_any()
                    }}
                </div>
            </section>
            <section class="pane-work" aria-label="Bill">
                {move || match (done.get(), card.get()) {
                    (Some(b), _) => view! { <Paid bill=b on_next=move || { done.set(None); card.set(None); load(); }/> }.into_any(),
                    (None, Some(c)) => view! { <Bill card=c services=services packages=packages accounts=accounts on_paid=move |b| { done.set(Some(b)); } on_back=move || card.set(None) on_aside=move || { card.set(None); load(); }/> }.into_any(),
                    (None, None) => view! { <Empty title="Pick a patient to bill" hint="Their tests and consultation are added to the bill for you."/> }.into_any(),
                }}
            </section>
        </div>
        <Show when=move || finding.get()>
            <NewBill on_close=Callback::new(move |c: Option<ReadyCard>| { finding.set(false); if c.is_some() { done.set(None); card.set(c); } })/>
        </Show>
    }
}

/// A bill for someone without a visit today: pick the patient, then add what they pay for.
#[component]
fn NewBill(on_close: Callback<Option<ReadyCard>>) -> impl IntoView {
    let search = RwSignal::new(String::new());
    let found = RwSignal::new(Vec::<Patient>::new());
    let error = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        let s = search.get();
        if s.trim().len() < 2 {
            found.set(vec![]);
            return;
        }
        spawn_local(async move {
            if let Ok(r) = api::get::<Data<Vec<Patient>>>(&format!("/patients?q={}", api::q(&s))).await
                && search.get_untracked() == s
            {
                found.set(r.data);
            }
        });
    });
    #[derive(Deserialize)]
    struct Owes {
        due: i64,
    }
    let pick = move |p: Patient| {
        spawn_local(async move {
            match api::get::<Owes>(&format!("/patients/{}", p.id)).await {
                Ok(o) => on_close.run(Some(ReadyCard {
                    encounter_id: String::new(),
                    invoice_id: String::new(),
                    patient_id: p.id,
                    patient_name: p.name,
                    age: p.age,
                    mrn: p.mrn,
                    token: None,
                    practitioner_id: None,
                    practitioner_name: None,
                    visit_date: String::new(),
                    since: 0,
                    reasons: vec![],
                    items: vec![],
                    earlier_due: o.due,
                })),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    view! {
        <super::settings::Sheet title="New bill" on_close=Callback::new(move |()| on_close.run(None))>
            <div class="sheet-body">
                <ErrorNote error=error/>
                <div class="field"><label for="nb-find">"Find the patient"</label>
                    <input id="nb-find" class="input" autocomplete="off" placeholder="Name, phone or MRN" prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))/>
                    <span class="hint">"For someone who pays without seeing a doctor today."</span></div>
                <div class="results list">
                    {move || found.get().into_iter().map(|p| {
                        let p2 = p.clone();
                        view! { <button class="li" on:click=move |_| pick(p2.clone())><strong class="grow clip">{p.name.clone()}</strong><span class="sub">{format!("{} {}", p.mrn, p.phone.clone().unwrap_or_default())}</span></button> }
                    }).collect_view()}
                </div>
            </div>
        </super::settings::Sheet>
    }
}

#[component]
fn Paid(bill: InvoiceOut, on_next: impl Fn() + Send + Sync + 'static) -> impl IntoView {
    let printing = RwSignal::new(None::<Paper>);
    let error = RwSignal::new(None::<String>);
    let id = bill.invoice_id.clone();
    view! {
        <div class="panel done">
            <span class="done-mark"><Icon name="check"/></span>
            <div>
                <h2>{if bill.billed_to.is_some() { "Billed" } else if bill.balance > 0 { "Billed, not all paid" } else { "Paid" }}</h2>
                <p class="muted">"Bill " <strong>{bill.invoice_no.clone()}</strong> {bill.receipt_no.clone().map(|r| format!(", receipt {r}"))}</p>
            </div>
            <div class="sum">
                    <span>"Bill total"</span><span>{rs(bill.total)}</span>
                    <span>"Received"</span><span>{rs(bill.amount_paid)}</span>
                    {(bill.balance > 0).then(|| view! { <span>"Balance"</span><span>{rs(bill.balance)}</span> })}
                    {bill.billed_to.clone().map(|t| view! { <span>"Billed to"</span><span>{t}</span> })}
                    {bill.change.filter(|c| *c > 0).map(|c| view! { <span class="total">"Give change"</span><span class="total">{rs(c)}</span> })}
                </div>
            <ErrorNote error=error/>
            <div class="row-end">
                <button class="btn" on:click=move |_| prints::print_bill(id.clone(), printing, error)>"Print bill"</button>
                <button class="btn primary" on:click=move |_| on_next()>"Next patient"</button>
            </div>
            <Printing what=printing/>
        </div>
    }
}

#[component]
fn Bill(
    card: ReadyCard,
    services: RwSignal<Vec<Service>>,
    packages: RwSignal<Vec<Package>>,
    accounts: RwSignal<Vec<CreditAccount>>,
    on_paid: impl Fn(InvoiceOut) + Clone + Send + Sync + 'static,
    on_back: impl Fn() + Send + Sync + 'static,
    on_aside: impl Fn() + Clone + Send + Sync + 'static,
) -> impl IntoView {
    let lines = RwSignal::new(
        card.items
            .iter()
            .map(|c| BillLine {
                charge_id: Some(c.id.clone()),
                service_id: None,
                package_id: None,
                name: c.description.clone(),
                price: c.unit_price,
                gst_pct: c.tax_rate,
                qty: c.quantity,
                include: true,
            })
            .collect::<Vec<_>>(),
    );
    let add = RwSignal::new(String::new());
    let discount = RwSignal::new(String::new());
    let bill_to = RwSignal::new("patient".to_owned());
    let account = RwSignal::new(String::new());
    let collect_due = RwSignal::new(card.earlier_due > 0);
    let method = RwSignal::new("cash".to_owned());
    let tendered = RwSignal::new(String::new());
    let reference = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let earlier_due = card.earlier_due;

    // Same rules as the server (clinicflow-domain), so the screen and the bill always agree.
    let sum = Memo::new(move |_| {
        let ls: Vec<Line> = lines
            .get()
            .into_iter()
            .filter(|l| l.include && l.qty > 0)
            .map(|l| Line { name: l.name, unit_price: Paise(l.price), qty: l.qty, gst_pct: l.gst_pct, price_includes_gst: false })
            .collect();
        totals(&ls, discount.get().trim().parse().unwrap_or(0)).ok()
    });
    let on_credit = move || bill_to.get() != "patient";
    let to_collect = move || {
        let bill = if on_credit() { 0 } else { sum.get().map(|t| t.total.0).unwrap_or(0) };
        bill + if collect_due.get() { earlier_due } else { 0 }
    };
    let change = move || parse_rupees(&tendered.get()).map(|t| t - to_collect()).filter(|c| *c >= 0);

    let patient_id = card.patient_id.clone();
    // Empty: a bill without a visit.
    let some = |s: &str| (!s.is_empty()).then(|| s.to_owned());
    let encounter_id = some(&card.encounter_id);
    let invoice_id = some(&card.invoice_id);
    let draft = StoredValue::new(card.invoice_id.clone());
    let aside = RwSignal::new(None::<String>);
    let put_aside = move |_| {
        let on_aside = on_aside.clone();
        let body = json!({"reason": aside.get_untracked()});
        super::settings::save(format!("/billing/ready/{}/put-aside", draft.get_value()), body, busy, error, move |_| on_aside());
    };
    let pay = move |_| {
        if busy.get() {
            return;
        }
        let on_paid = on_paid.clone();
        let m = method.get();
        let charges: Vec<_> =
            lines.get().iter().filter(|l| l.include && l.charge_id.is_some()).map(|l| json!({"id": l.charge_id, "quantity": l.qty})).collect();
        let extra: Vec<_> =
            lines.get().iter().filter(|l| l.include && l.service_id.is_some()).map(|l| json!({"service_id": l.service_id, "quantity": l.qty})).collect();
        let mut package_ids: Vec<String> = lines.get().iter().filter(|l| l.include).filter_map(|l| l.package_id.clone()).collect();
        package_ids.dedup();
        let package_lines: Vec<_> = package_ids.iter().map(|id| json!({"package_id": id})).collect();
        let credit = on_credit().then(|| account.get()).filter(|a| !a.is_empty());
        if on_credit() && credit.is_none() {
            error.set(Some("Pick the insurance or company to bill".into()));
            return;
        }
        let collecting = to_collect() > 0;
        let payment = collecting.then(|| {
            json!({
                "method": m,
                "tendered": if m == "cash" { parse_rupees(&tendered.get()) } else { None },
                "reference": if m == "cash" { None } else { Some(reference.get()).filter(|r| !r.trim().is_empty()) },
            })
        });
        let body = json!({
            "patient_id": patient_id, "encounter_id": encounter_id, "invoice_id": invoice_id, "charges": charges, "extra": extra, "packages": package_lines,
            "discount_pct": discount.get().trim().parse::<i64>().unwrap_or(0),
            "credit_account_id": credit, "payment": payment, "collect_dues": collect_due.get(),
        });
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::post::<Data<InvoiceOut>>("/billing/invoices", body).await {
                Ok(b) => on_paid(b.data),
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };

    let add_service = move |id: String| {
        if let Some(pid) = id.strip_prefix("pkg:") {
            if let Some(p) = packages.get().into_iter().find(|p| p.id == pid) {
                let shares = split_price(p.price, &p.items.iter().map(|i| i.list_price * i.quantity).collect::<Vec<_>>());
                lines.update(|ls| {
                    for (i, share) in p.items.iter().zip(shares) {
                        let (qty, price, name) = if share % i.quantity == 0 {
                            (i.quantity, share / i.quantity, format!("{} — {}", i.name, p.name))
                        } else {
                            (1, share, format!("{} × {} — {}", i.name, i.quantity, p.name))
                        };
                        ls.push(BillLine {
                            charge_id: None,
                            service_id: None,
                            package_id: Some(p.id.clone()),
                            name,
                            price,
                            gst_pct: i.tax_rate,
                            qty,
                            include: true,
                        });
                    }
                });
            }
        } else if let Some(s) = services.get().into_iter().find(|s| s.id == id) {
            lines.update(|ls| {
                ls.push(BillLine {
                    charge_id: None,
                    service_id: Some(s.id),
                    package_id: None,
                    name: s.name,
                    price: s.default_price,
                    gst_pct: s.tax_rate,
                    qty: 1,
                    include: true,
                })
            });
        }
        add.set(String::new());
    };

    let sub = [
        card.token.clone().unwrap_or_default(),
        card.mrn.clone(),
        card.age.map(|a| format!("{a} y")).unwrap_or_default(),
        card.practitioner_name.clone().unwrap_or_default(),
    ]
    .into_iter()
    .filter(|p| !p.is_empty())
    .collect::<Vec<_>>()
    .join(", ");

    view! {
        <div class="bill-grid">
            <div class="bill-main">
                <div class="bill-head">
                    <button class="btn icon back" aria-label="Back to the list" on:click=move |_| on_back()><Icon name="back"/></button>
                    <div class="grow">
                        <h2>{card.patient_name.clone()}</h2>
                        <span class="muted">{sub}</span>
                    </div>
                </div>
                <div class="panel">
                    <table class="lines">
                        <thead><tr><th class="c-chk"></th><th>"Item"</th><th>"Qty"</th><th class="amt">"Amount"</th></tr></thead>
                        <tbody>
                            {move || lines.get().into_iter().enumerate().map(|(i, l)| view! {
                                <tr>
                                    <td class="c-chk"><input type="checkbox" aria-label=format!("Include {}", l.name) prop:checked=l.include on:change={
                                        let pkg = l.package_id.clone();
                                        move |ev| {
                                            let on = event_target_checked(&ev);
                                            // A package's lines go together.
                                            lines.update(|ls| match &pkg {
                                                Some(p) => ls.iter_mut().filter(|x| x.package_id.as_ref() == Some(p)).for_each(|x| x.include = on),
                                                None => ls[i].include = on,
                                            });
                                        }
                                    }/></td>
                                    <td class="c-item">{l.name.clone()}{(l.gst_pct > 0).then(|| view! { <div class="muted small">{format!("GST {}%", l.gst_pct)}</div> })}</td>
                                    <td class="c-qty">{if l.package_id.is_some() {
                                        view! { <span class="muted">{l.qty}</span> }.into_any()
                                    } else {
                                        view! { <Stepper value=l.qty min=1 label="Quantity" on_change=Callback::new(move |q| lines.update(|ls| ls[i].qty = q))/> }.into_any()
                                    }}</td>
                                    <td class="amt">{rs(l.price * l.qty)}</td>
                                </tr>
                            }).collect_view()}
                        </tbody>
                    </table>
                    <div class="add-row">
                        <div class="field">
                            <label for="addsvc">"Add a test or service"</label>
                            <select id="addsvc" class="input" prop:value=move || add.get() on:change=move |ev| add_service(event_target_value(&ev))>
                                <option value="">"Pick one"</option>
                                {move || (!packages.get().is_empty()).then(|| view! {
                                    <optgroup label="Packages">
                                        {packages.get().into_iter().map(|p| view! { <option value=format!("pkg:{}", p.id)>{format!("{}, {}", p.name, rs(p.price))}</option> }).collect_view()}
                                    </optgroup>
                                })}
                                {move || services.get().into_iter().map(|s| view! { <option value=s.id.clone()>{format!("{}, {}", s.name, rs(s.default_price))}</option> }).collect_view()}
                            </select>
                        </div>
                        <div class="field">
                            <label for="billdisc">"Discount %"</label>
                            <input id="billdisc" class="input num" inputmode="numeric" prop:value=move || discount.get() on:input=move |ev| discount.set(event_target_value(&ev))/>
                        </div>
                    </div>
                </div>
                {(!draft.get_value().is_empty()).then(|| {
                    let put_aside = StoredValue::new(put_aside.clone());
                    view! {
                        <Show when=move || aside.get().is_some() fallback=move || view! { <button class="btn small ghost" on:click=move |_| aside.set(Some(String::new()))>"Nothing to bill…"</button> }>
                            <div class="panel section">
                                <div class="field"><label for="ba-why">"Why is there nothing to bill?"</label>
                                    <input id="ba-why" class="input" autocomplete="off" placeholder="e.g. Free review" prop:value=move || aside.get().unwrap_or_default() on:input=move |ev| aside.set(Some(event_target_value(&ev)))/></div>
                                <div class="row-end">
                                    <button class="btn" on:click=move |_| aside.set(None)>"Cancel"</button>
                                    <button class="btn primary" disabled=move || busy.get() on:click=move |ev| put_aside.with_value(|p| p(ev))>"Take off the list"</button>
                                </div>
                            </div>
                        </Show>
                    }
                })}
                <div class="panel section">
                    <div class="section-title">"Bill to"</div>
                    <Chips options=vec![("patient".into(), "Patient".into()), ("insurance".into(), "Insurance".into()), ("company".into(), "Company".into())] selected=bill_to label="Bill to"/>
                    <Show when=on_credit>
                        <select class="input" aria-label="Insurance or company" prop:value=move || account.get() on:change=move |ev| account.set(event_target_value(&ev))>
                            <option value="">"Pick the insurance or company"</option>
                            {move || accounts.get().into_iter().filter(|a| (bill_to.get() == "insurance") == (a.kind == "insurance")).map(|a| view! { <option value=a.id.clone()>{a.name.clone()}</option> }).collect_view()}
                        </select>
                    </Show>
                    {(earlier_due > 0).then(|| view! {
                        <label class="check note warn">
                            <input type="checkbox" prop:checked=move || collect_due.get() on:change=move |ev| collect_due.set(event_target_checked(&ev))/>
                            {format!("Also collect earlier due {}", rs(earlier_due))}
                        </label>
                    })}
                </div>
            </div>
            <aside class="bill-pay" aria-label="Payment">
                <div class="sum">
                    {move || sum.get().map(|t| view! {
                        <span>"Subtotal"</span><span>{rs(t.subtotal.0)}</span>
                        {(t.discount.0 > 0).then(|| view! { <span>"Discount"</span><span>{format!("− {}", rs(t.discount.0))}</span> })}
                        {(t.gst.0 > 0).then(|| view! { <span>"GST"</span><span>{rs(t.gst.0)}</span> })}
                        {(t.round_off.0 != 0).then(|| view! { <span>"Round off"</span><span>{rs(t.round_off.0)}</span> })}
                        <span>"This bill"</span><span>{rs(t.total.0)}</span>
                    })}
                    <span class="total">"Collect"</span><span class="total">{move || rs(to_collect())}</span>
                </div>
                <Show when=move || { to_collect() > 0 } fallback=|| view! { <p class="muted">"Nothing to collect now. The bill goes to the insurance or company."</p> }>
                    <Chips options=super::methods() selected=method label="Payment"/>
                    {move || if method.get() == "cash" {
                        view! {
                            <div class="field">
                                <label for="cash">"Cash given (₹)"</label>
                                <input id="cash" class="input num" inputmode="decimal" prop:value=move || tendered.get() on:input=move |ev| tendered.set(event_target_value(&ev))/>
                                {move || change().map(|c| view! { <p class="note ok">"Give change " <strong class="num">{rs(c)}</strong></p> })}
                            </div>
                        }.into_any()
                    } else {
                        view! {
                            <div class="field">
                                <label for="payref">"Reference no."</label>
                                <input id="payref" class="input" prop:value=move || reference.get() on:input=move |ev| reference.set(event_target_value(&ev))/>
                            </div>
                        }.into_any()
                    }}
                </Show>
                <div class="paybar">
                    <ErrorNote error=error/>
                    <button class="btn pay" disabled=move || busy.get() || sum.get().is_none() || lines.with(|l| !l.iter().any(|l| l.include)) on:click=pay>
                        {move || if to_collect() > 0 { format!("Pay {}", rs(to_collect())) } else { "Bill".to_owned() }}
                    </button>
                </div>
            </aside>
        </div>
    }
}
