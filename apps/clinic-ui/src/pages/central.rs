//! Stock → Central store (mock-up docs/mockups/central-store.html, port step 7h): the clinic that buys for the others
//! sees what they need, makes their transfers, and orders what it lacks itself.

use super::settings::save;
use super::stock::{Supplier, get};
use super::transfers::packs;
use clinicflow_ui_kit::{Empty, ErrorNote, parse_rupees, rs};
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Place {
    id: String,
    name: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Need {
    medicine_id: String,
    name: String,
    form: String,
    pack_size: i64,
    on_shelf: i64,
    coming: i64,
    level: i64,
    ask: i64,
    central_has: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Branch {
    clinic: Place,
    lines: Vec<Need>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Buy {
    medicine_id: String,
    name: String,
    form: String,
    pack_size: i64,
    on_shelf: i64,
    on_order: i64,
    promised: i64,
    packs: i64,
    supplier_id: Option<String>,
    cost_per_pack: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Month {
    transfers: i64,
    came_pct: i64,
    hours: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(crate) struct Overview {
    clinics: Vec<Place>,
    central: Option<Place>,
    mine: bool,
    /// Company administrators choose the central store.
    can_choose: bool,
    branches: Vec<Branch>,
    buy: Vec<Buy>,
    month: Month,
}

impl Overview {
    pub(crate) fn useful(&self) -> bool {
        self.clinics.len() > 1 && (self.mine || self.can_choose)
    }
}

fn number(s: &str) -> i64 {
    if s.trim().is_empty() { 0 } else { s.trim().parse().unwrap_or(-1) }
}

fn time_word(hours: i64) -> String {
    match hours {
        ..=1 => "within an hour or so".into(),
        2..=47 => format!("in {hours} hours"),
        h => format!("in {} days", h / 24),
    }
}

/// What was typed for a line. An empty or 0 number leaves the line out.
#[derive(Clone, Debug, Default, PartialEq)]
struct Typed {
    n: String,
    supplier: String,
    cost: String,
}

#[component]
pub fn CentralStore(data: RwSignal<Option<Overview>>, reload: Callback<()>) -> impl IntoView {
    let error = RwSignal::new(None::<String>);
    let done = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let suppliers = RwSignal::new(None::<Vec<Supplier>>);
    get("/pharmacy/suppliers".into(), suppliers, error);
    // (clinic, medicine) → units to send; medicine → what to buy.
    let give = RwSignal::new(BTreeMap::<(String, String), String>::new());
    let buy = RwSignal::new(BTreeMap::<String, Typed>::new());
    Effect::new(move |_| {
        let Some(o) = data.get() else { return };
        give.set(
            o.branches
                .iter()
                .flat_map(|b| b.lines.iter().map(|l| ((b.clinic.id.clone(), l.medicine_id.clone()), l.ask.min(l.central_has).to_string())))
                .collect(),
        );
        buy.set(
            o.buy
                .iter()
                .map(|l| {
                    let cost = l.cost_per_pack.map(|c| format!("{}.{:02}", c / 100, c % 100)).unwrap_or_default();
                    (l.medicine_id.clone(), Typed { n: l.packs.to_string(), supplier: l.supplier_id.clone().unwrap_or_default(), cost })
                })
                .collect(),
        );
    });
    let post = move |url: &'static str, body, word: &'static str| {
        done.set(None);
        save(url.into(), body, busy, error, move |v| {
            let n = v["made"].as_i64().unwrap_or(0);
            done.set((n > 0).then(|| format!("Made {n} {word}{}.", if n == 1 { "" } else { "s" })));
            reload.run(());
        });
    };
    let supply = move || {
        let lines: Vec<_> = give.with_untracked(|g| {
            g.iter().filter(|(_, n)| number(n) != 0).map(|((c, m), n)| json!({"clinic_id": c, "medicine_id": m, "quantity": number(n)})).collect()
        });
        post("/pharmacy/central/supply", json!({"lines": lines}), "transfer");
    };
    let order = move || {
        let mut lines = vec![];
        for (id, t) in buy.get_untracked().iter().filter(|(_, t)| number(&t.n) != 0) {
            let name =
                data.with_untracked(|d| d.as_ref().and_then(|d| d.buy.iter().find(|b| &b.medicine_id == id).map(|b| b.name.clone()))).unwrap_or_default();
            let Some(cost) = parse_rupees(&t.cost) else {
                error.set(Some(format!("{name}: write the cost of a pack")));
                return;
            };
            if t.supplier.is_empty() {
                error.set(Some(format!("{name}: choose the supplier")));
                return;
            }
            lines.push(json!({"medicine_id": id, "supplier_id": t.supplier, "packs": number(&t.n), "cost_per_pack": cost}));
        }
        post("/pharmacy/central/order", json!({"lines": lines}), "draft order");
    };
    let typed = move |id: &str, f: fn(&Typed) -> &String| buy.with(|b| b.get(id).map(|t| f(t).clone()).unwrap_or_default());
    let change = move |id: &str, f: &dyn Fn(&mut Typed)| buy.update(|b| f(b.entry(id.to_owned()).or_default()));
    view! {
        <ErrorNote error=error/>
        {move || done.get().map(|d| view! { <p class="note ok" role="status">{d}</p> })}
        {move || data.get().map(|o| {
            let chosen = o.central.as_ref().map(|c| c.id.clone()).unwrap_or_default();
            let none = chosen.is_empty();
            let m = o.month.clone();
            let central_name = o.central.as_ref().map(|c| c.name.clone()).unwrap_or_default();
            view! {
                <div class="spread order-head">
                    <p class="muted">{if none {
                        "One clinic can buy for the others. Choose which one.".to_string()
                    } else if m.transfers > 0 {
                        format!("Last 30 days: {} transfer{} received, {} % of what was asked came, usually {}.", m.transfers, if m.transfers == 1 { "" } else { "s" }, m.came_pct, time_word(m.hours))
                    } else {
                        format!("{central_name} buys for your other clinics.")
                    }}</p>
                    {o.can_choose.then(|| view! {
                        <label class="inline-field">"Central store"<select class="input" disabled=move || busy.get()
                            on:change=move |ev| post("/pharmacy/central/choose", json!({"clinic": event_target_value(&ev)}), "")>
                            <option value="" selected=none>"None"</option>
                            {o.clinics.iter().map(|c| view! { <option value=c.id.clone() selected=c.id == chosen>{c.name.clone()}</option> }).collect_view()}
                        </select></label>
                    })}
                </div>
                {(!none).then(|| view! {
                    <div class="panel">
                        <div class="section"><h3>"What the clinics need"</h3></div>
                        {if o.branches.is_empty() {
                            view! { <Empty title="Every clinic has enough" hint="A medicine shows here when a clinic reaches its reorder level."/> }.into_any()
                        } else {
                            view! {
                                {o.branches.iter().map(|b| {
                                    let clinic = b.clinic.id.clone();
                                    view! {
                                        <div class="table-wrap"><table class="grid gr-lines">
                                            <thead><tr><th>{b.clinic.name.clone()}</th><th class="num">"They have"</th><th class="num hide-sm">"Coming"</th><th class="num hide-sm">"Reorder at"</th><th class="num">"You have"</th><th class="num">"Send"</th></tr></thead>
                                            <tbody>{b.lines.iter().map(|l| {
                                                let key = (clinic.clone(), l.medicine_id.clone());
                                                let (k1, k2) = (key.clone(), key);
                                                let (form, size) = (l.form.clone(), l.pack_size);
                                                let k3 = k1.clone();
                                                view! {
                                                    <tr>
                                                        <td><b>{l.name.clone()}</b><div class="sub">{format!("needs {}", l.ask)}</div></td>
                                                        <td class="num">{l.on_shelf}</td><td class="num hide-sm">{l.coming}</td><td class="num hide-sm">{l.level}</td><td class="num">{l.central_has}</td>
                                                        <td class="num"><input class="input" inputmode="numeric" autocomplete="off" aria-label=format!("Send {} to {}", l.name, b.clinic.name)
                                                            prop:value=move || give.with(|g| g.get(&k1).cloned().unwrap_or_default())
                                                            on:input=move |ev| give.update(|g| { g.insert(k2.clone(), event_target_value(&ev)); })/>
                                                            <div class="sub">{move || packs(&form, size, give.with(|g| g.get(&k3).map(|n| number(n)).unwrap_or(0)))}</div></td>
                                                    </tr>
                                                }
                                            }).collect_view()}</tbody>
                                        </table></div>
                                    }
                                }).collect_view()}
                                <div class="section actions">
                                    <span class="muted">"One transfer for each clinic. Leave 0 to skip a medicine; ask for more than you have to buy it below."</span>
                                    <button class="btn primary" disabled=move || busy.get() || give.with(|g| g.values().all(|n| number(n) == 0)) on:click=move |_| supply()>"Make transfers"</button>
                                </div>
                            }.into_any()
                        }}
                    </div>
                    <div class="panel">
                        <div class="section"><h3>"What to buy"</h3></div>
                        {if o.buy.is_empty() {
                            view! { <Empty title="Nothing to buy" hint="This lists what the transfers above and your own reorder levels need, after what is on order."/> }.into_any()
                        } else {
                            view! {
                                <div class="table-wrap"><table class="grid gr-lines">
                                    <thead><tr><th>"Medicine"</th><th class="num hide-sm">"You have"</th><th class="num hide-sm">"Promised"</th><th class="num hide-sm">"On order"</th><th class="num">"Packs"</th><th>"Supplier"</th><th class="num">"Cost a pack"</th></tr></thead>
                                    <tbody>{o.buy.iter().map(|l| {
                                        let id = StoredValue::new(l.medicine_id.clone());
                                        view! {
                                            <tr>
                                                <td><b>{l.name.clone()}</b><div class="sub">{format!("{} of {}{}", super::stock::pack_word(&l.form), l.pack_size, l.cost_per_pack.map(|c| format!(" · last {}", rs(c))).unwrap_or_default())}</div></td>
                                                <td class="num hide-sm">{l.on_shelf}</td><td class="num hide-sm">{l.promised}</td><td class="num hide-sm">{l.on_order}</td>
                                                <td class="num"><input class="input" inputmode="numeric" autocomplete="off" aria-label=format!("Packs of {}", l.name)
                                                    prop:value=move || id.with_value(|i| typed(i, |t| &t.n))
                                                    on:input=move |ev| { let v = event_target_value(&ev); id.with_value(|i| change(i, &|t| t.n = v.clone())); }/></td>
                                                <td><select class="input" aria-label=format!("Supplier of {}", l.name)
                                                    on:change=move |ev| { let v = event_target_value(&ev); id.with_value(|i| change(i, &|t| t.supplier = v.clone())); }>
                                                    <option value="">"Choose…"</option>
                                                    {move || suppliers.get().unwrap_or_default().into_iter().map(|s| {
                                                        let me = s.id.clone();
                                                        view! { <option value=s.id.clone() selected=move || id.with_value(|i| typed(i, |t| &t.supplier)) == me>{s.name.clone()}</option> }
                                                    }).collect_view()}
                                                </select></td>
                                                <td class="num"><input class="input" inputmode="decimal" autocomplete="off" aria-label=format!("Cost of a pack of {}", l.name)
                                                    prop:value=move || id.with_value(|i| typed(i, |t| &t.cost))
                                                    on:input=move |ev| { let v = event_target_value(&ev); id.with_value(|i| change(i, &|t| t.cost = v.clone())); }/></td>
                                            </tr>
                                        }
                                    }).collect_view()}</tbody>
                                </table></div>
                                <div class="section actions">
                                    <span class="muted">"One draft for each supplier. Send them on from Orders."</span>
                                    <button class="btn primary" disabled=move || busy.get() || buy.with(|b| b.values().all(|t| number(&t.n) == 0)) on:click=move |_| order()>"Make draft orders"</button>
                                </div>
                            }.into_any()
                        }}
                    </div>
                })}
            }
        })}
    }
}
