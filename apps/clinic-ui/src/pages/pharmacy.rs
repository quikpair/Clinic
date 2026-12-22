//! Pharmacy counter (docs/mockups/pharmacy-counter.html): prescriptions waiting on the left, the sale on the right.
//! Prices are MRP (GST included); the batch with the nearest expiry is used first.

use crate::api::{self, Data, q};
use crate::app::Ctx;
use crate::model::{BillOut, Medicine, RxCard};
use crate::util::ago;
use clinicflow_domain::Paise;
use clinicflow_domain::billing::{Line, totals};
use clinicflow_ui_kit::{Badge, Chips, Empty, ErrorNote, parse_rupees, rs};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;

#[derive(Clone, Debug, PartialEq)]
struct SaleLine {
    written_as: Option<String>,
    medicine: Option<Medicine>,
    qty: i64,
}

#[component]
pub fn Pharmacy() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let rx = RwSignal::new(Vec::<RxCard>::new());
    let error = RwSignal::new(None::<String>);
    // None: nothing open; Some(None): walk-in sale; Some(Some(card)): prescription.
    let open = RwSignal::new(None::<Option<RxCard>>);
    let done = RwSignal::new(None::<BillOut>);

    let load = move || {
        spawn_local(async move {
            match api::get::<Data<Vec<RxCard>>>("/pharmacy/prescriptions").await {
                Ok(r) => rx.set(r.data),
                Err(e) => {
                    ctx.check(&e);
                    error.set(Some(e));
                }
            }
        })
    };
    load();

    view! {
        <ErrorNote error=error/>
        <div class="counter" class:picked=move || open.get().is_some() || done.get().is_some()>
            <section class="queue panel" aria-label="Prescriptions">
                <div class="section spread">
                    <h2>"Prescriptions"</h2>
                    <button class="btn small" on:click=move |_| { done.set(None); open.set(Some(None)); }>"Walk-in sale"</button>
                </div>
                <div class="list">
                    {move || {
                        let list = rx.get();
                        if list.is_empty() {
                            return view! { <Empty title="No prescriptions waiting" hint="When a doctor finishes, the medicines show here."/> }.into_any();
                        }
                        list.into_iter().map(|c| {
                            let c2 = c.clone();
                            let id = c.id.clone();
                            let missing = c.items.iter().filter(|i| i.medicine.is_none()).count();
                            view! {
                                <button class="li" class:on=move || open.get().flatten().is_some_and(|x| x.id == id) on:click=move |_| { done.set(None); open.set(Some(Some(c2.clone()))); }>
                                    <span class="token">{c.token.clone()}</span>
                                    <div class="grow">
                                        <div class="spread"><strong>{c.patient_name.clone()}</strong><span class="muted">{ago(c.created_at)}</span></div>
                                        <div class="muted">{format!("{} · {} medicines", c.doctor_name, c.items.len())}</div>
                                        {(missing > 0).then(|| view! { <div class="tags"><Badge tone="warn">{format!("{missing} typed by doctor")}</Badge></div> })}
                                    </div>
                                </button>
                            }
                        }).collect_view().into_any()
                    }}
                </div>
            </section>
            <section class="bill">
                {move || match (done.get(), open.get()) {
                    (Some(b), _) => view! {
                        <div class="panel"><div class="section">
                            <p class="note ok">"Sold. Bill " <strong>{b.bill_no.clone()}</strong></p>
                            <div class="sum">
                                <span>"Total"</span><span>{rs(b.total)}</span>
                                {b.change.filter(|c| *c > 0).map(|c| view! { <span class="total">"Give change"</span><span class="total">{rs(c)}</span> })}
                            </div>
                            <button class="btn primary" style="margin-top:1rem" on:click=move |_| { done.set(None); open.set(None); load(); }>"Next"</button>
                        </div></div>
                    }.into_any(),
                    (None, Some(card)) => view! { <Sale card=card on_sold=move |b| done.set(Some(b)) on_back=move || open.set(None)/> }.into_any(),
                    (None, None) => view! { <div class="panel"><Empty title="Pick a prescription" hint="Or start a walk-in sale."/></div> }.into_any(),
                }}
            </section>
        </div>
    }
}

#[component]
fn Sale(card: Option<RxCard>, on_sold: impl Fn(BillOut) + Clone + Send + Sync + 'static, on_back: impl Fn() + Send + Sync + 'static) -> impl IntoView {
    let lines = RwSignal::new(
        card.as_ref()
            .map(|c| {
                c.items
                    .iter()
                    .map(|i| SaleLine { written_as: Some(format!("{} · {} × {} d", i.written_as, i.dose, i.days)), medicine: i.medicine.clone(), qty: i.qty })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
    );
    let search = RwSignal::new(String::new());
    let found = RwSignal::new(Vec::<Medicine>::new());
    // Which typed line the search fills (None: adds a new line).
    let filling = RwSignal::new(None::<usize>);
    let discount = RwSignal::new(String::new());
    let method = RwSignal::new("cash".to_owned());
    let tendered = RwSignal::new(String::new());
    let reference = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

    Effect::new(move |_| {
        let s = search.get();
        if s.trim().len() < 2 {
            found.set(vec![]);
            return;
        }
        spawn_local(async move {
            if let Ok(r) = api::get::<Data<Vec<Medicine>>>(&format!("/pharmacy/medicines?q={}", q(&s))).await
                && search.get_untracked() == s
            {
                found.set(r.data);
            }
        });
    });

    let sum = Memo::new(move |_| {
        let ls: Vec<Line> = lines
            .get()
            .into_iter()
            .filter_map(|l| {
                l.medicine.filter(|_| l.qty > 0).map(|m| Line {
                    name: m.name,
                    unit_price: Paise(m.mrp_per_unit),
                    qty: l.qty,
                    gst_pct: m.gst_pct,
                    price_includes_gst: true,
                })
            })
            .collect();
        if ls.is_empty() { None } else { totals(&ls, discount.get().trim().parse().unwrap_or(0)).ok() }
    });
    let total = move || sum.get().map(|t| t.total.0).unwrap_or(0);

    let pick = move |m: Medicine| {
        lines.update(|ls| match filling.get_untracked() {
            Some(i) if i < ls.len() => ls[i].medicine = Some(m),
            _ => ls.push(SaleLine { written_as: None, medicine: Some(m), qty: 1 }),
        });
        filling.set(None);
        search.set(String::new());
    };

    let rx_id = card.as_ref().map(|c| c.id.clone());
    let patient_id = card.as_ref().map(|c| c.patient_id.clone());
    let sell = move |_| {
        if busy.get() {
            return;
        }
        let on_sold = on_sold.clone();
        let m = method.get();
        let body = json!({
            "patient_id": patient_id, "prescription_id": rx_id,
            "lines": lines.get().iter().filter_map(|l| l.medicine.as_ref().filter(|_| l.qty > 0).map(|md| json!({"medicine_id": md.id, "qty": l.qty}))).collect::<Vec<_>>(),
            "discount_pct": discount.get().trim().parse::<i64>().unwrap_or(0),
            "payment": {"method": m, "tendered": if m == "cash" { parse_rupees(&tendered.get()) } else { None },
                        "reference": if m == "cash" { None } else { Some(reference.get()).filter(|r| !r.trim().is_empty()) }},
        });
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::post::<Data<BillOut>>("/pharmacy/sales", body).await {
                Ok(b) => on_sold(b.data),
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };

    let title = card.as_ref().map(|c| c.patient_name.clone()).unwrap_or_else(|| "Walk-in sale".into());
    let sub = card.as_ref().map(|c| format!("{} · {} · {}", c.token, c.mrn, c.doctor_name)).unwrap_or_default();
    view! {
        <div class="panel">
            <div class="section">
                <button class="btn ghost small back" on:click=move |_| on_back()>"‹ Back"</button>
                <h2>{title}</h2>
                <span class="muted">{sub}</span>
            </div>
            <div class="section">
                <table class="lines">
                    <thead><tr><th>"Medicine"</th><th>"Qty"</th><th class="amt">"Amount"</th><th></th></tr></thead>
                    <tbody>
                        {move || lines.get().into_iter().enumerate().map(|(i, l)| view! {
                            <tr>
                                <td>
                                    {match &l.medicine {
                                        Some(m) => view! {
                                            <div>
                                                <strong>{m.name.clone()}</strong>
                                                {(m.schedule != "otc").then(|| view! { <span>" "<Badge tone="warn">{format!("Sch {}", m.schedule.to_uppercase())}</Badge></span> })}
                                                <div class="muted">{format!("{} in stock · batch {} · exp {}", m.in_stock, m.next_batch.clone().unwrap_or("—".into()), m.next_expiry.clone().unwrap_or("—".into()))}</div>
                                                {(l.qty > m.in_stock).then(|| view! { <div class="note bad">{format!("Only {} in stock", m.in_stock)}</div> })}
                                            </div>
                                        }.into_any(),
                                        None => view! {
                                            <div>
                                                <Badge tone="warn">"Typed by doctor"</Badge>
                                                <div>{l.written_as.clone().unwrap_or_default()}</div>
                                                <button class="btn small" on:click=move |_| filling.set(Some(i))>"Pick medicine"</button>
                                            </div>
                                        }.into_any(),
                                    }}
                                    {l.written_as.clone().filter(|_| l.medicine.is_some()).map(|w| view! { <div class="muted">{w}</div> })}
                                </td>
                                <td><input class="input qty" inputmode="numeric" aria-label="Quantity" prop:value=l.qty.to_string() on:change=move |ev| { let q = event_target_value(&ev).trim().parse().unwrap_or(0).max(0); lines.update(|ls| ls[i].qty = q); }/></td>
                                <td class="amt">{l.medicine.as_ref().map(|m| rs(m.mrp_per_unit * l.qty)).unwrap_or_default()}</td>
                                <td><button class="btn ghost small" aria-label="Remove" on:click=move |_| lines.update(|ls| { ls.remove(i); })>"✕"</button></td>
                            </tr>
                        }).collect_view()}
                    </tbody>
                </table>
                <div class="field" style="margin-top:.7rem">
                    <label for="msearch">{move || if filling.get().is_some() { "Pick the medicine for the typed line" } else { "Add medicine" }}</label>
                    <input id="msearch" class="input" autocomplete="off" placeholder="Name or generic" prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))/>
                </div>
                <div class="list">
                    {move || found.get().into_iter().map(|m| {
                        let m2 = m.clone();
                        view! {
                            <button class="li" on:click=move |_| pick(m2.clone())>
                                <div class="grow"><strong>{m.name.clone()}</strong><div class="muted">{format!("{} · {} in stock", m.generic, m.in_stock)}</div></div>
                                <span class="num">{format!("{}/{}", rs(m.mrp_per_unit), m.unit)}</span>
                            </button>
                        }
                    }).collect_view()}
                </div>
            </div>
            <div class="section">
                <div class="sum">
                    {move || sum.get().map(|t| view! {
                        <span>"MRP total"</span><span>{rs(t.subtotal.0)}</span>
                        {(t.discount.0 > 0).then(|| view! { <span>"Discount"</span><span>{format!("− {}", rs(t.discount.0))}</span> })}
                        <span class="muted">"GST included"</span><span class="muted">{rs(t.gst.0)}</span>
                    })}
                    <span class="total">"Collect"</span><span class="total">{move || rs(total())}</span>
                </div>
                <input class="input" style="max-width:9rem;margin-top:.6rem" inputmode="numeric" placeholder="Discount %" aria-label="Discount percent" prop:value=move || discount.get() on:input=move |ev| discount.set(event_target_value(&ev))/>
            </div>
            <div class="section">
                <Chips options=super::methods() selected=method label="Payment"/>
                {move || if method.get() == "cash" {
                    view! {
                        <div class="row" style="margin-top:.6rem">
                            <input class="input" style="max-width:12rem" inputmode="decimal" placeholder="Cash given (₹)" aria-label="Cash given" prop:value=move || tendered.get() on:input=move |ev| tendered.set(event_target_value(&ev))/>
                            {move || parse_rupees(&tendered.get()).map(|t| t - total()).filter(|c| *c >= 0).map(|c| view! { <strong>{format!("Change {}", rs(c))}</strong> })}
                        </div>
                    }.into_any()
                } else {
                    view! { <input class="input" style="margin-top:.6rem" placeholder="Reference no." aria-label="Reference number" prop:value=move || reference.get() on:input=move |ev| reference.set(event_target_value(&ev))/> }.into_any()
                }}
                <ErrorNote error=error/>
                <button class="btn pay" style="margin-top:.8rem" disabled=move || busy.get() || total() == 0 on:click=sell>
                    {move || format!("Pay {}", rs(total()))}
                </button>
            </div>
        </div>
    }
}
