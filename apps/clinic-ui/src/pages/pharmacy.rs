//! Pharmacy counter (docs/mockups/pharmacy-counter.html): prescriptions waiting on the left, the sale on the right.
//! Prices are MRP (GST included); the batch with the nearest expiry is used first.

use crate::api::{self, Data, q};
use crate::app::Ctx;
use crate::model::{InvoiceOut, Medicine, RxCard};
use crate::util::{ago, clock};
use clinicflow_domain::Paise;
use clinicflow_domain::billing::{Line, totals};
use clinicflow_ui_kit::{Badge, Chips, Empty, ErrorNote, Icon, Stepper, parse_rupees, rs};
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
    let done = RwSignal::new(None::<InvoiceOut>);
    let printing = RwSignal::new(None::<super::prints::Paper>);
    let returns = RwSignal::new(false);

    let load = move || {
        spawn_local(async move {
            match api::get::<Data<Vec<RxCard>>>("/pharmacy/prescriptions").await {
                // The open prescription reads what changed (kept aside, put back) from here.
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
        <Show when=move || !returns.get() fallback=move || view! { <super::sale_returns::Returns on_back=Callback::new(move |_| { returns.set(false); load(); })/> }>
        <div class="counter" class:picked=move || open.get().is_some() || done.get().is_some()>
            <section class="pane-list" aria-label="Prescriptions">
                <div class="pane-head">
                    <div class="spread">
                        <h2>"Prescriptions"</h2>
                        <div class="row">
                            <button class="btn small" on:click=move |_| { done.set(None); open.set(None); returns.set(true); }>"Returns"</button>
                            <button class="btn small" on:click=move |_| { done.set(None); open.set(Some(None)); }><Icon name="plus"/>"Walk-in sale"</button>
                        </div>
                    </div>
                    <ErrorNote error=error/>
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
                                <button class="li conv" class:on=move || open.get().flatten().is_some_and(|x| x.id == id) on:click=move |_| { done.set(None); open.set(Some(Some(c2.clone()))); }>
                                    <span class="token">{c.token.clone().unwrap_or_else(|| "—".into())}</span>
                                    <div class="grow">
                                        <div class="spread"><strong class="clip">{c.patient_name.clone()}</strong><span class="sub">{ago(c.created_at)}</span></div>
                                        <div class="sub clip">{format!("{}, {} medicines", c.practitioner_name.clone().unwrap_or_default(), c.items.len())}</div>
                                        {(missing > 0 || c.held_until.is_some()).then(|| view! { <div class="tags">
                                            {(missing > 0).then(|| view! { <Badge tone="warn">{format!("{missing} typed by doctor")}</Badge> })}
                                            {c.held_until.map(|t| view! { <Badge tone="ok">{format!("Kept aside till {}", clock(t))}</Badge> })}
                                        </div> })}
                                    </div>
                                </button>
                            }
                        }).collect_view().into_any()
                    }}
                </div>
            </section>
            <section class="pane-work" aria-label="Sale">
                {move || match (done.get(), open.get()) {
                    (Some(b), _) => view! {
                        <div class="panel done">
                            <span class="done-mark"><Icon name="check"/></span>
                            <div>
                                <h2>"Paid"</h2>
                                <p class="muted">"Bill " <strong>{b.invoice_no.clone()}</strong></p>
                            </div>
                            <div class="sum">
                                <span>"Total"</span><span>{rs(b.total)}</span>
                                {b.change.filter(|c| *c > 0).map(|c| view! { <span class="total">"Give change"</span><span class="total">{rs(c)}</span> })}
                            </div>
                            <div class="row-end">
                                <button class="btn" on:click={ let id = b.invoice_id.clone(); move |_| super::prints::print_bill(id.clone(), printing, error) }>"Print bill"</button>
                                <button class="btn primary" on:click=move |_| { done.set(None); open.set(None); load(); }>"Next patient"</button>
                            </div>
                            <super::prints::Printing what=printing/>
                        </div>
                    }.into_any(),
                    (None, Some(card)) => view! { <Sale card=card list=rx on_sold=move |b| done.set(Some(b)) on_back=move || open.set(None) reload=Callback::new(move |()| load())/> }.into_any(),
                    (None, None) => view! { <Empty title="Pick a prescription" hint="Or start a walk-in sale."/> }.into_any(),
                }}
            </section>
        </div>
        </Show>
    }
}

#[component]
fn Sale(
    card: Option<RxCard>,
    list: RwSignal<Vec<RxCard>>,
    on_sold: impl Fn(InvoiceOut) + Clone + Send + Sync + 'static,
    on_back: impl Fn() + Send + Sync + 'static,
    reload: Callback<()>,
) -> impl IntoView {
    let lines = RwSignal::new(
        card.as_ref()
            .map(|c| {
                c.items
                    .iter()
                    .map(|i| SaleLine {
                        written_as: Some(format!("{}, {} × {} d", i.medicine_name, i.frequency, i.duration_days)),
                        medicine: i.medicine.clone(),
                        qty: i.quantity,
                    })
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
                    unit_price: Paise(m.mrp),
                    qty: l.qty,
                    gst_pct: m.tax_rate,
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

    // A scanner types the barcode and presses Enter: the one medicine it names goes on the bill.
    let scan = move || {
        let s = search.get_untracked();
        if s.trim().len() < 2 {
            return;
        }
        spawn_local(async move {
            match api::get::<Data<Vec<Medicine>>>(&format!("/pharmacy/medicines?q={}", q(s.trim()))).await {
                Ok(r) if search.get_untracked() == s => match &r.data[..] {
                    [one] => {
                        let line = lines.with_untracked(|ls| ls.iter().position(|l| l.medicine.as_ref().is_some_and(|m| m.id == one.id)));
                        match line.filter(|_| filling.get_untracked().is_none()) {
                            Some(i) => {
                                lines.update(|ls| ls[i].qty += 1);
                                search.set(String::new());
                            }
                            None => pick(one.clone()),
                        }
                        error.set(None);
                    }
                    [] => error.set(Some(format!("No medicine for {}", s.trim()))),
                    _ => {}
                },
                Ok(_) => {}
                Err(e) => error.set(Some(e)),
            }
        });
    };

    // The prescription as it is now. Keeping aside changes the stock counts; what was typed in the sale stays.
    let opened = StoredValue::new(card.clone());
    let current = Memo::new(move |_| {
        let old = opened.get_value()?;
        Some(list.with(|l| l.iter().find(|c| c.id == old.id).cloned()).unwrap_or(old))
    });
    Effect::new(move |_| {
        let Some(card) = current.get() else { return };
        let counted = |m: &Medicine| card.items.iter().filter_map(|i| i.medicine.as_ref()).find(|n| n.id == m.id && *n != m).cloned();
        if lines.with_untracked(|ls| ls.iter().any(|l| l.medicine.as_ref().is_some_and(|m| counted(m).is_some()))) {
            lines.update(|ls| {
                for m in ls.iter_mut().filter_map(|l| l.medicine.as_mut()) {
                    if let Some(new) = counted(m) {
                        *m = new;
                    }
                }
            });
        }
    });
    let held = Memo::new(move |_| current.with(|c| c.as_ref().and_then(|c| c.held_until)));
    let order = StoredValue::new(card.as_ref().map(|c| c.pharmacy_order_id.clone()));
    let keepable =
        Memo::new(move |_| current.with(|c| c.as_ref().is_some_and(|c| c.items.iter().any(|i| i.medicine.as_ref().is_some_and(|m| m.in_stock > 0)))));
    let keep = move |on: bool| {
        let Some(id) = order.get_value().filter(|_| !busy.get_untracked()) else { return };
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let r = api::post::<serde_json::Value>(&format!("/pharmacy/orders/{id}/{}", if on { "keep" } else { "put-back" }), json!({})).await;
            busy.set(false);
            match r {
                Ok(_) => reload.run(()),
                Err(e) => error.set(Some(e)),
            }
        });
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
            "lines": lines.get().iter().filter_map(|l| l.medicine.as_ref().filter(|_| l.qty > 0).map(|md| json!({"medicine_id": md.id, "quantity": l.qty}))).collect::<Vec<_>>(),
            "discount_pct": discount.get().trim().parse::<i64>().unwrap_or(0),
            "payment": {"method": m, "tendered": if m == "cash" { parse_rupees(&tendered.get()) } else { None },
                        "reference": if m == "cash" { None } else { Some(reference.get()).filter(|r| !r.trim().is_empty()) }},
        });
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::post::<Data<InvoiceOut>>("/pharmacy/sales", body).await {
                Ok(b) => on_sold(b.data),
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };

    let title = card.as_ref().map(|c| c.patient_name.clone()).unwrap_or_else(|| "Walk-in sale".into());
    let sub = card
        .as_ref()
        .map(|c| {
            [c.token.clone().unwrap_or_default(), c.mrn.clone(), c.practitioner_name.clone().unwrap_or_default()]
                .into_iter()
                .filter(|p| !p.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    view! {
        <div class="bill-grid">
            <div class="bill-main">
                <div class="bill-head">
                    <button class="btn icon back" aria-label="Back to the list" on:click=move |_| on_back()><Icon name="back"/></button>
                    <div class="grow">
                        <h2>{title}</h2>
                        <span class="muted">{sub}</span>
                    </div>
                    {move || match held.get() {
                        Some(_) => Some(view! { <button class="btn small" disabled=move || busy.get() on:click=move |_| keep(false)>"Put back"</button> }.into_any()),
                        None if keepable.get() => Some(view! { <button class="btn small" disabled=move || busy.get() on:click=move |_| keep(true)>"Keep aside"</button> }.into_any()),
                        None => None,
                    }}
                </div>
                {move || held.get().map(|t| view! { <p class="note ok">{format!("Kept aside till {}. After that the medicines go back on the shelf by themselves.", clock(t))}</p> })}
                <div class="panel">
                    <table class="lines rx">
                        <thead><tr><th>"Medicine"</th><th>"Qty"</th><th class="amt">"Amount"</th><th class="c-x"></th></tr></thead>
                        <tbody>
                            {move || lines.get().into_iter().enumerate().map(|(i, l)| view! {
                                <tr>
                                    <td class="c-item">
                                        {match &l.medicine {
                                            Some(m) => view! {
                                                <div>
                                                    <strong>{m.name.clone()}</strong>
                                                    {(m.schedule != "otc").then(|| view! { <span>" "<Badge tone="warn">{format!("Sch {}", m.schedule.to_uppercase())}</Badge></span> })}
                                                    <div class="muted small">{format!("{} in stock, batch {}, exp {}", m.in_stock, m.next_batch.clone().unwrap_or("—".into()), m.next_expiry.clone().unwrap_or("—".into()))}</div>
                                                    {(l.qty > m.in_stock).then(|| view! { <div class="note bad">{format!("Only {} in stock", m.in_stock)}</div> })}
                                                </div>
                                            }.into_any(),
                                            None => view! {
                                                <div class="row">
                                                    <div class="grow">
                                                        <Badge tone="warn">"Typed by doctor"</Badge>
                                                        <div>{l.written_as.clone().unwrap_or_default()}</div>
                                                    </div>
                                                    <button class="btn small" on:click=move |_| filling.set(Some(i))>"Pick medicine"</button>
                                                </div>
                                            }.into_any(),
                                        }}
                                        {l.written_as.clone().filter(|_| l.medicine.is_some()).map(|w| view! { <div class="muted small">{w}</div> })}
                                    </td>
                                    <td class="c-qty"><Stepper value=l.qty label="Quantity" on_change=Callback::new(move |q| lines.update(|ls| ls[i].qty = q))/></td>
                                    <td class="amt">{l.medicine.as_ref().map(|m| rs(m.mrp * l.qty)).unwrap_or_default()}</td>
                                    <td class="c-x"><button class="btn icon ghost" aria-label="Remove" on:click=move |_| lines.update(|ls| { ls.remove(i); })><Icon name="close"/></button></td>
                                </tr>
                            }).collect_view()}
                        </tbody>
                    </table>
                    <div class="section">
                        <div class="field">
                            <label for="msearch">{move || if filling.get().is_some() { "Pick the medicine for the typed line" } else { "Add medicine" }}</label>
                            <input id="msearch" class="input" autocomplete="off" placeholder="Name, generic, or scan the barcode" prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))
                                on:keydown=move |ev| if ev.key() == "Enter" { ev.prevent_default(); scan(); }/>
                        </div>
                        <div class="results list">
                            {move || found.get().into_iter().map(|m| {
                                let m2 = m.clone();
                                view! {
                                    <button class="li" on:click=move |_| pick(m2.clone())>
                                        <div class="grow"><strong>{m.name.clone()}</strong><div class="sub">{format!("{}, {} in stock", m.generic_name.clone().unwrap_or_default(), m.in_stock)}</div></div>
                                        <span class="num">{format!("{}/{}", rs(m.mrp), m.unit)}</span>
                                    </button>
                                }
                            }).collect_view()}
                        </div>
                    </div>
                </div>
            </div>
            <aside class="bill-pay" aria-label="Payment">
                <div class="sum">
                    {move || sum.get().map(|t| view! {
                        <span>"MRP total"</span><span>{rs(t.subtotal.0)}</span>
                        {(t.discount.0 > 0).then(|| view! { <span>"Discount"</span><span>{format!("− {}", rs(t.discount.0))}</span> })}
                        <span class="muted">"GST included"</span><span class="muted">{rs(t.gst.0)}</span>
                    })}
                    <span class="total">"Collect"</span><span class="total">{move || rs(total())}</span>
                </div>
                <div class="field">
                    <label for="rxdisc">"Discount %"</label>
                    <input id="rxdisc" class="input num" inputmode="numeric" prop:value=move || discount.get() on:input=move |ev| discount.set(event_target_value(&ev))/>
                </div>
                <Chips options=super::methods() selected=method label="Payment"/>
                {move || if method.get() == "cash" {
                    view! {
                        <div class="field">
                            <label for="rxcash">"Cash given (₹)"</label>
                            <input id="rxcash" class="input num" inputmode="decimal" prop:value=move || tendered.get() on:input=move |ev| tendered.set(event_target_value(&ev))/>
                            {move || parse_rupees(&tendered.get()).map(|t| t - total()).filter(|c| *c >= 0).map(|c| view! { <p class="note ok">"Give change " <strong class="num">{rs(c)}</strong></p> })}
                        </div>
                    }.into_any()
                } else {
                    view! {
                        <div class="field">
                            <label for="rxref">"Reference no."</label>
                            <input id="rxref" class="input" prop:value=move || reference.get() on:input=move |ev| reference.set(event_target_value(&ev))/>
                        </div>
                    }.into_any()
                }}
                <div class="paybar">
                    <ErrorNote error=error/>
                    <button class="btn pay" disabled=move || busy.get() || total() == 0 on:click=sell>
                        {move || format!("Pay {}", rs(total()))}
                    </button>
                </div>
            </aside>
        </div>
    }
}
