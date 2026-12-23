//! Pharmacy counter → Returns (mock-up docs/mockups/pharmacy-returns-orders.html, port step 7e): find a sale, say how
//! many of each medicine came back and whether it goes back on the shelf, and give the money back.

use super::settings::save;
use super::stock::get;
use crate::api::q;
use crate::util::ago;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Icon, rs};
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct SaleRow {
    id: String,
    sale_no: String,
    #[serde(default)]
    invoice_no: Option<String>,
    #[serde(default)]
    patient_name: Option<String>,
    total: i64,
    returned: i64,
    created_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Item {
    id: String,
    name: String,
    batch_no: String,
    quantity: i64,
    returned_quantity: i64,
    line_total: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Back {
    return_no: String,
    total: i64,
    off_due: i64,
    refunded: i64,
    reason: String,
    #[serde(default)]
    returned_by_name: Option<String>,
    returned_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Detail {
    #[serde(flatten)]
    sale: SaleRow,
    items: Vec<Item>,
    returns: Vec<Back>,
}

#[component]
pub fn Returns(on_back: Callback<()>) -> impl IntoView {
    let search = RwSignal::new(String::new());
    let sales = RwSignal::new(None::<Vec<SaleRow>>);
    let error = RwSignal::new(None::<String>);
    let open = RwSignal::new(None::<String>);
    let load = move || get(format!("/pharmacy/sales?q={}", q(&search.get_untracked())), sales, error);
    load();
    view! {
        <div class="counter" class:picked=move || open.get().is_some()>
            <section class="pane-list" aria-label="Sales">
                <div class="pane-head">
                    <div class="spread">
                        <h2>"Returns"</h2>
                        <button class="btn small" on:click=move |_| on_back.run(())>"Prescriptions"</button>
                    </div>
                    <input class="input" type="search" placeholder="Sale or bill number, MRN or name" aria-label="Find a sale"
                        prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))
                        on:keydown=move |ev| if ev.key() == "Enter" { load(); }/>
                    <ErrorNote error=error/>
                </div>
                <div class="list">
                    {move || match sales.get() {
                        None => view! { <p class="section muted">"Loading…"</p> }.into_any(),
                        Some(v) if v.is_empty() => view! { <Empty title="No sales found" hint="Sales of the last 30 days show here."/> }.into_any(),
                        Some(v) => v.into_iter().map(|s| {
                            let (id, id2) = (s.id.clone(), s.id.clone());
                            view! {
                                <button class="li" class:on=move || open.get().as_deref() == Some(id2.as_str()) on:click=move |_| open.set(Some(id.clone()))>
                                    <div class="grow">
                                        <div class="spread"><strong class="clip">{s.patient_name.clone().unwrap_or_else(|| "Walk-in".into())}</strong><b>{rs(s.total)}</b></div>
                                        <div class="sub clip">{format!("{} · {}", s.invoice_no.clone().unwrap_or(s.sale_no.clone()), ago(s.created_at))}</div>
                                        {(s.returned > 0).then(|| view! { <div class="tags"><Badge tone="warn">{format!("{} returned", rs(s.returned))}</Badge></div> })}
                                    </div>
                                </button>
                            }
                        }).collect_view().into_any(),
                    }}
                </div>
            </section>
            <section class="pane-work" aria-label="Return">
                {move || match open.get() {
                    Some(id) => view! { <ReturnPanel id=id done=Callback::new(move |_| load())/> }.into_any(),
                    None => view! { <Empty title="Pick a sale" hint="Then say what came back."/> }.into_any(),
                }}
            </section>
        </div>
    }
}

/// A change to one sale item's pick: (item, quantity coming back, back on the shelf).
type Edit = Box<dyn Fn(&mut (String, i64, bool))>;

#[component]
fn ReturnPanel(id: String, done: Callback<()>) -> impl IntoView {
    let detail = RwSignal::new(None::<Detail>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let reason = RwSignal::new(String::new());
    let result = RwSignal::new(None::<Value>);
    // Per sale item: (quantity coming back, back on the shelf).
    let picks = RwSignal::new(Vec::<(String, i64, bool)>::new());
    let id = StoredValue::new(id);
    let load = move || get(format!("/pharmacy/sales/{}", id.get_value()), detail, error);
    load();
    Effect::new(move |_| {
        if let Some(d) = detail.get() {
            picks.set(d.items.iter().map(|i| (i.id.clone(), 0, true)).collect());
        }
    });
    let pick = move |item: &str| picks.with(|p| p.iter().find(|x| x.0 == item).cloned().map(|x| (x.1, x.2)).unwrap_or((0, true)));
    let set = move |item: String, f: Edit| {
        picks.update(|p| {
            if let Some(x) = p.iter_mut().find(|x| x.0 == item) {
                f(x);
            }
        })
    };
    // What comes back, worked out as the server does (the share of each line's total).
    let back = move || {
        detail.with(|d| {
            d.as_ref().map_or(0, |d| {
                d.items
                    .iter()
                    .map(|i| {
                        let n = pick(&i.id).0;
                        let share = |k: i64| (i.line_total as i128 * k as i128 / i.quantity.max(1) as i128) as i64;
                        share(i.returned_quantity + n) - share(i.returned_quantity)
                    })
                    .sum::<i64>()
            })
        })
    };
    let count = move || picks.with(|p| p.iter().map(|x| x.1).sum::<i64>());
    let submit = move |_| {
        let lines: Vec<Value> =
            picks.get_untracked().into_iter().filter(|x| x.1 > 0).map(|(i, n, shelf)| json!({"sale_item_id": i, "quantity": n, "to_shelf": shelf})).collect();
        save(format!("/pharmacy/sales/{}/return", id.get_value()), json!({"lines": lines, "reason": reason.get_untracked()}), busy, error, move |v| {
            result.set(Some(v));
            reason.set(String::new());
            load();
            done.run(());
        });
    };
    view! {
        <div class="panel">
            {move || detail.get().map(|d| view! {
                <div class="section">
                    <h2>{d.sale.patient_name.clone().unwrap_or_else(|| "Walk-in".into())}</h2>
                    <p class="muted">{format!("{} · {} · {}", d.sale.invoice_no.clone().unwrap_or_default(), d.sale.sale_no, rs(d.sale.total))}</p>
                </div>
                <ErrorNote error=error/>
                {move || result.get().map(|v| view! {
                    <div class="section done-note">
                        <Icon name="check"/>
                        <div><b>{format!("Returned {}", v["return_no"].as_str().unwrap_or(""))}</b>
                            <p class="muted">{
                                let (r, off) = (v["refunded"].as_i64().unwrap_or(0), v["off_due"].as_i64().unwrap_or(0));
                                match (r > 0, off > 0) {
                                    (true, true) => format!("Give back {}; {} taken off what was owed.", rs(r), rs(off)),
                                    (true, false) => format!("Give back {}.", rs(r)),
                                    _ => format!("{} taken off what was owed.", rs(off)),
                                }
                            }</p></div>
                    </div>
                })}
                <div class="table-wrap"><table class="grid">
                    <thead><tr><th>"Medicine"</th><th class="num">"Sold"</th><th>"Coming back"</th><th>"Goes to"</th></tr></thead>
                    <tbody>
                        {d.items.iter().map(|i| {
                            let left = i.quantity - i.returned_quantity;
                            let it = StoredValue::new(i.id.clone());
                            let n = move || pick(&it.get_value()).0;
                            let shelf = move || pick(&it.get_value()).1;
                            let change = move |f: Edit| set(it.get_value(), f);
                            let before = if i.returned_quantity > 0 { format!(" · {} already back", i.returned_quantity) } else { String::new() };
                            view! {
                                <tr>
                                    <td><b>{i.name.clone()}</b><div class="sub">{format!("batch {}{before}", i.batch_no)}</div></td>
                                    <td class="num">{i.quantity}</td>
                                    <td>{if left == 0 { view! { <span class="muted">"All back"</span> }.into_any() } else { view! {
                                        <div class="stepper">
                                            <button class="btn icon" aria-label="Fewer" disabled=move || n() == 0 on:click=move |_| change(Box::new(|x| x.1 -= 1))>"−"</button>
                                            <b>{n}</b>
                                            <button class="btn icon" aria-label="More" disabled=move || left <= n() on:click=move |_| change(Box::new(|x| x.1 += 1))>"+"</button>
                                        </div>
                                    }.into_any() }}</td>
                                    <td>{move || (n() != 0).then(|| view! {
                                        <div class="chips" role="radiogroup" aria-label="Goes to">
                                            <button class="chip" role="radio" aria-checked=move || shelf().to_string() class:on=shelf on:click=move |_| change(Box::new(|x| x.2 = true))>"Shelf"</button>
                                            <button class="chip" role="radio" aria-checked=move || (!shelf()).to_string() class:on=move || !shelf() on:click=move |_| change(Box::new(|x| x.2 = false))>"Damaged"</button>
                                        </div>
                                    })}</td>
                                </tr>
                            }
                        }).collect_view()}
                    </tbody>
                </table></div>
                {(!d.returns.is_empty()).then(|| view! {
                    <div class="section">
                        <h3>"Returned before"</h3>
                        {d.returns.iter().map(|r| view! {
                            <div class="spread sub"><span>{format!("{} · {} · {} · {}", r.return_no, r.reason, r.returned_by_name.clone().unwrap_or_default(), ago(r.returned_at))}</span>
                                <span>{format!("− {}{}", rs(r.total), if r.off_due > 0 { format!(" ({} off what was owed)", rs(r.off_due)) } else if r.refunded > 0 { " given back".into() } else { String::new() })}</span></div>
                        }).collect_view()}
                    </div>
                })}
                <Show when=move || count() != 0>
                    <div class="section field">
                        <label for="sr-why">"Why"</label>
                        <input id="sr-why" class="input" autocomplete="off" prop:value=move || reason.get() on:input=move |ev| reason.set(event_target_value(&ev))/>
                    </div>
                    <div class="section spread">
                        <span>"Comes to "<b>{move || rs(back())}</b></span>
                        <button class="btn primary" disabled=move || busy.get() || reason.with(|r| r.trim().is_empty()) on:click=submit>
                            {move || format!("Return {} {}", count(), if count() == 1 { "medicine" } else { "medicines" })}</button>
                    </div>
                </Show>
            })}
        </div>
    }
}
