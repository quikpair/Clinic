//! Reception billing counter (docs/mockups/reception-billing.html): "Ready to bill" on the left with a doctor
//! filter; the bill on the right with Bill to (Patient / Insurance / Company), earlier due, and Pay.

use crate::api::{self, Data};
use crate::app::Ctx;
use crate::model::{BillOut, CreditAccount, ReadyCard, Service};
use crate::util::ago;
use clinicflow_domain::Paise;
use clinicflow_domain::billing::{Line, totals};
use clinicflow_ui_kit::{Badge, Chips, Empty, ErrorNote, parse_rupees, rs};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;

#[derive(Clone, Debug, PartialEq)]
struct BillLine {
    charge_id: Option<String>,
    service_id: Option<String>,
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
    let accounts = RwSignal::new(Vec::<CreditAccount>::new());
    let doctor = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let card = RwSignal::new(None::<ReadyCard>);
    let done = RwSignal::new(None::<BillOut>);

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
        if let Ok(a) = api::get::<Data<Vec<CreditAccount>>>("/billing/accounts").await {
            accounts.set(a.data);
        }
    });

    let shown = move || {
        let d = doctor.get();
        cards.get().into_iter().filter(|c| d.is_empty() || c.doctor_id == d).collect::<Vec<_>>()
    };

    view! {
        <ErrorNote error=error/>
        <div class="counter" class:picked=move || card.get().is_some() || done.get().is_some()>
            <section class="queue panel" aria-label="Ready to bill">
                <div class="section">
                    <div class="spread"><h2>"Ready to bill"</h2><span class="badge">{move || shown().len()}</span></div>
                    <div style="margin-top:.6rem">
                        {move || {
                            let mut seen = Vec::<(String, String)>::new();
                            for c in cards.get() {
                                if !seen.iter().any(|(id, _)| *id == c.doctor_id) {
                                    seen.push((c.doctor_id.clone(), c.doctor_name.clone()));
                                }
                            }
                            let mut opts = vec![(String::new(), "All".to_owned())];
                            opts.extend(seen);
                            view! { <Chips options=opts selected=doctor label="Doctor"/> }
                        }}
                    </div>
                </div>
                <div class="list">
                    {move || {
                        let list = shown();
                        if list.is_empty() {
                            return view! { <Empty title="Nobody waiting to pay" hint="Patients appear here when the doctor finishes or a test must be paid first."/> }.into_any();
                        }
                        list.into_iter().map(|c| {
                            let c2 = c.clone();
                            let id = c.visit_id.clone();
                            view! {
                                <button class="li" class:on=move || card.get().is_some_and(|x| x.visit_id == id) on:click=move |_| { done.set(None); card.set(Some(c2.clone())); }>
                                    <span class="token">{c.token.clone()}</span>
                                    <div class="grow">
                                        <div class="spread"><strong>{c.patient_name.clone()}</strong><span class="muted">{ago(c.since)}</span></div>
                                        <div class="muted">{c.doctor_name.clone()}</div>
                                        <div class="tags">
                                            {c.reasons.iter().map(|r| { let (t, s) = reason_tag(r); view! { <Badge tone=t>{s}</Badge> } }).collect_view()}
                                        </div>
                                    </div>
                                </button>
                            }
                        }).collect_view().into_any()
                    }}
                </div>
            </section>
            <section class="bill" aria-label="Bill">
                {move || match (done.get(), card.get()) {
                    (Some(b), _) => view! { <Paid bill=b on_next=move || { done.set(None); card.set(None); load(); }/> }.into_any(),
                    (None, Some(c)) => view! { <Bill card=c services=services accounts=accounts on_paid=move |b| { done.set(Some(b)); } on_back=move || card.set(None)/> }.into_any(),
                    (None, None) => view! { <div class="panel"><Empty title="Pick a patient on the left" hint="Their tests and consultation are added to the bill for you."/></div> }.into_any(),
                }}
            </section>
        </div>
    }
}

#[component]
fn Paid(bill: BillOut, on_next: impl Fn() + Send + Sync + 'static) -> impl IntoView {
    view! {
        <div class="panel">
            <div class="section">
                <p class="note ok">"Paid. Bill " <strong>{bill.bill_no.clone()}</strong> {bill.receipt_no.clone().map(|r| format!(", receipt {r}"))}</p>
                <div class="sum">
                    <span>"Bill total"</span><span>{rs(bill.total)}</span>
                    <span>"Received"</span><span>{rs(bill.paid)}</span>
                    {(bill.balance > 0).then(|| view! { <span>"Balance"</span><span>{rs(bill.balance)}</span> })}
                    {bill.billed_to.clone().map(|t| view! { <span>"Billed to"</span><span>{t}</span> })}
                    {bill.change.filter(|c| *c > 0).map(|c| view! { <span class="total">"Give change"</span><span class="total">{rs(c)}</span> })}
                </div>
                <button class="btn primary" style="margin-top:1rem" on:click=move |_| on_next()>"Next patient"</button>
            </div>
        </div>
    }
}

#[component]
fn Bill(
    card: ReadyCard,
    services: RwSignal<Vec<Service>>,
    accounts: RwSignal<Vec<CreditAccount>>,
    on_paid: impl Fn(BillOut) + Clone + Send + Sync + 'static,
    on_back: impl Fn() + Send + Sync + 'static,
) -> impl IntoView {
    let lines = RwSignal::new(
        card.items
            .iter()
            .map(|c| BillLine {
                charge_id: Some(c.id.clone()),
                service_id: None,
                name: c.name.clone(),
                price: c.price,
                gst_pct: c.gst_pct,
                qty: c.qty,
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
    let visit_id = card.visit_id.clone();
    let pay = move |_| {
        if busy.get() {
            return;
        }
        let on_paid = on_paid.clone();
        let m = method.get();
        let charges: Vec<_> = lines.get().iter().filter(|l| l.include && l.charge_id.is_some()).map(|l| json!({"id": l.charge_id, "qty": l.qty})).collect();
        let extra: Vec<_> =
            lines.get().iter().filter(|l| l.include && l.service_id.is_some()).map(|l| json!({"service_id": l.service_id, "qty": l.qty})).collect();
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
            "patient_id": patient_id, "visit_id": visit_id, "charges": charges, "extra": extra,
            "discount_pct": discount.get().trim().parse::<i64>().unwrap_or(0),
            "credit_account_id": credit, "payment": payment, "collect_dues": collect_due.get(),
        });
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::post::<Data<BillOut>>("/billing/bills", body).await {
                Ok(b) => on_paid(b.data),
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };

    let add_service = move |id: String| {
        if let Some(s) = services.get().into_iter().find(|s| s.id == id) {
            lines.update(|ls| {
                ls.push(BillLine { charge_id: None, service_id: Some(s.id), name: s.name, price: s.price, gst_pct: s.gst_pct, qty: 1, include: true })
            });
        }
        add.set(String::new());
    };

    view! {
        <div class="panel">
            <div class="section spread">
                <div>
                    <button class="btn ghost small back" on:click=move |_| on_back()>"‹ Back"</button>
                    <h2>{card.patient_name.clone()}</h2>
                    <span class="muted">{format!("{} · {}{} · {}", card.token, card.mrn, card.age.map(|a| format!(" · {a} y")).unwrap_or_default(), card.doctor_name)}</span>
                </div>
            </div>
            <div class="section">
                <table class="lines">
                    <thead><tr><th></th><th>"Item"</th><th>"Qty"</th><th class="amt">"Amount"</th></tr></thead>
                    <tbody>
                        {move || lines.get().into_iter().enumerate().map(|(i, l)| view! {
                            <tr>
                                <td><input type="checkbox" aria-label=format!("Include {}", l.name) prop:checked=l.include on:change=move |ev| { let on = event_target_checked(&ev); lines.update(|ls| ls[i].include = on); }/></td>
                                <td>{l.name.clone()}{(l.gst_pct > 0).then(|| view! { <span class="muted">{format!("  GST {}%", l.gst_pct)}</span> })}</td>
                                <td><input class="input qty" inputmode="numeric" aria-label="Quantity" prop:value=l.qty.to_string() on:change=move |ev| { let q = event_target_value(&ev).trim().parse().unwrap_or(1).max(1); lines.update(|ls| ls[i].qty = q); }/></td>
                                <td class="amt">{rs(l.price * l.qty)}</td>
                            </tr>
                        }).collect_view()}
                    </tbody>
                </table>
                <div class="row" style="margin-top:.6rem">
                    <select class="input grow" aria-label="Add a service" prop:value=move || add.get() on:change=move |ev| add_service(event_target_value(&ev))>
                        <option value="">"+ Add a test or service"</option>
                        {move || services.get().into_iter().map(|s| view! { <option value=s.id.clone()>{format!("{} — {}", s.name, rs(s.price))}</option> }).collect_view()}
                    </select>
                    <input class="input" style="max-width:8rem" inputmode="numeric" placeholder="Discount %" aria-label="Discount percent" prop:value=move || discount.get() on:input=move |ev| discount.set(event_target_value(&ev))/>
                </div>
            </div>
            <div class="section">
                <div class="section-title">"Bill to"</div>
                <Chips options=vec![("patient".into(), "Patient".into()), ("insurance".into(), "Insurance".into()), ("company".into(), "Company".into())] selected=bill_to label="Bill to"/>
                <Show when=on_credit>
                    <select class="input" style="margin-top:.6rem" aria-label="Insurance or company" prop:value=move || account.get() on:change=move |ev| account.set(event_target_value(&ev))>
                        <option value="">"Pick…"</option>
                        {move || accounts.get().into_iter().filter(|a| (bill_to.get() == "insurance") == (a.kind == "insurance")).map(|a| view! { <option value=a.id.clone()>{a.name.clone()}</option> }).collect_view()}
                    </select>
                </Show>
                {(earlier_due > 0).then(|| view! {
                    <label class="row note warn" style="margin-top:.7rem">
                        <input type="checkbox" prop:checked=move || collect_due.get() on:change=move |ev| collect_due.set(event_target_checked(&ev))/>
                        {format!("Also collect earlier due {}", rs(earlier_due))}
                    </label>
                })}
            </div>
            <div class="section">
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
            </div>
            <div class="section">
                <Show when=move || { to_collect() > 0 } fallback=|| view! { <p class="muted">"Nothing to collect now; the bill goes to the insurance or company."</p> }>
                    <Chips options=super::methods() selected=method label="Payment"/>
                    {move || if method.get() == "cash" {
                        view! {
                            <div class="row" style="margin-top:.6rem">
                                <input class="input" style="max-width:12rem" inputmode="decimal" placeholder="Cash given (₹)" aria-label="Cash given" prop:value=move || tendered.get() on:input=move |ev| tendered.set(event_target_value(&ev))/>
                                {move || change().map(|c| view! { <strong>{format!("Change {}", rs(c))}</strong> })}
                            </div>
                        }.into_any()
                    } else {
                        view! { <input class="input" style="margin-top:.6rem" placeholder="Reference no." aria-label="Reference number" prop:value=move || reference.get() on:input=move |ev| reference.set(event_target_value(&ev))/> }.into_any()
                    }}
                </Show>
                <ErrorNote error=error/>
                <button class="btn pay" style="margin-top:.8rem" disabled=move || busy.get() || sum.get().is_none() on:click=pay>
                    {move || if to_collect() > 0 { format!("Pay {}", rs(to_collect())) } else { "Bill".to_owned() }}
                </button>
            </div>
        </div>
    }
}
