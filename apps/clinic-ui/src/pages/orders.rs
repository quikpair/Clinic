//! Stock → Orders (mock-up docs/mockups/pharmacy-returns-orders.html, port step 7e): what is running low, purchase
//! orders (draft → sent → approved → goods come), approval above an amount by the pharmacy manager.

use super::settings::{Sheet, save};
use super::stock::{ReceiveSheet, Row, Shelf, Supplier, get, pack_word, role};
use crate::api::{self, Data, q};
use crate::util::ago;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Icon, parse_rupees, rs};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Order {
    id: String,
    order_no: String,
    supplier_id: String,
    #[serde(default)]
    supplier_name: Option<String>,
    status: String,
    total: i64,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    created_by_name: Option<String>,
    created_at: i64,
    #[serde(default)]
    approved_by_name: Option<String>,
    #[serde(default)]
    cancel_reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Item {
    medicine_id: String,
    name: String,
    pack_size: i64,
    packs: i64,
    received_packs: i64,
    cost_per_pack: i64,
    tax_rate: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Detail {
    #[serde(flatten)]
    order: Order,
    items: Vec<Item>,
    approval_above: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Suggestion {
    medicine_id: String,
    name: String,
    pack_size: i64,
    on_shelf: i64,
    on_order: i64,
    suggested_packs: i64,
    #[serde(default)]
    supplier_id: Option<String>,
    #[serde(default)]
    supplier_name: Option<String>,
    #[serde(default)]
    cost_per_pack: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Limit {
    above: i64,
}

fn status_badge(status: &str) -> impl IntoView + use<> {
    let (tone, text) = match status {
        "draft" => ("", "Draft"),
        "waiting" => ("warn", "Waiting for approval"),
        "approved" => ("info", "Approved"),
        "partly_received" => ("info", "Part came"),
        "received" => ("ok", "Received"),
        _ => ("", "Cancelled"),
    };
    view! { <Badge tone=tone>{text}</Badge> }
}

/// A line being written: what the editor starts from.
#[derive(Clone, Debug, PartialEq)]
struct Start {
    supplier_id: Option<String>,
    lines: Vec<(String, String, i64, i64, i64, i64)>, // medicine id, name, pack size, GST %, packs, cost per pack
    notes: String,
}

#[component]
pub fn Orders() -> impl IntoView {
    let orders = RwSignal::new(None::<Vec<Order>>);
    let low = RwSignal::new(None::<Vec<Suggestion>>);
    let limit = RwSignal::new(None::<Limit>);
    let error = RwSignal::new(None::<String>);
    let open = RwSignal::new(None::<String>);
    // Some((order id when changing a draft, start)).
    let editing = RwSignal::new(None::<(Option<String>, Start)>);
    let receiving = RwSignal::new(None::<String>);
    let load = move || {
        get("/pharmacy/orders".into(), orders, error);
        get("/pharmacy/orders/suggestions".into(), low, error);
        get("/pharmacy/orders/limit".into(), limit, error);
    };
    load();
    let reload = Callback::new(move |_| load());
    view! {
        <div class="spread order-head">
            <p class="muted">{move || limit.get().map(|l| format!("Orders above {} need approval from the pharmacy manager.", rs(l.above)))}</p>
            <button class="btn primary" on:click=move |_| editing.set(Some((None, Start { supplier_id: None, lines: vec![], notes: String::new() })))><Icon name="plus"/>"New order"</button>
        </div>
        <ErrorNote error=error/>
        {move || low.get().filter(|l| !l.is_empty()).map(|list| view! {
            <div class="panel">
                <div class="section"><h3>"Running low"</h3></div>
                <div class="table-wrap"><table class="grid">
                    <thead><tr><th>"Medicine"</th><th class="num">"On shelf"</th><th class="num">"Coming"</th><th class="num">"Order"</th><th>"Last from"</th><th></th></tr></thead>
                    <tbody>
                        {list.into_iter().map(|s| {
                            let s2 = s.clone();
                            view! {
                                <tr>
                                    <td><b>{s.name.clone()}</b></td>
                                    <td class="num">{s.on_shelf}</td>
                                    <td class="num">{s.on_order}</td>
                                    <td class="num">{format!("{} × {}", s.suggested_packs, s.pack_size)}</td>
                                    <td>{s.supplier_name.clone().map(|n| format!("{n}, {}", rs(s.cost_per_pack.unwrap_or(0)))).unwrap_or_else(|| "—".into())}</td>
                                    <td><button class="btn small" on:click=move |_| {
                                        let s = s2.clone();
                                        editing.set(Some((None, Start {
                                            supplier_id: s.supplier_id.clone(),
                                            lines: vec![(s.medicine_id.clone(), s.name.clone(), s.pack_size, -1, s.suggested_packs, s.cost_per_pack.unwrap_or(0))],
                                            notes: String::new(),
                                        })));
                                    }>"Order"</button></td>
                                </tr>
                            }
                        }).collect_view()}
                    </tbody>
                </table></div>
            </div>
        })}
        <div class="lab-split" style="--cols:minmax(130px,1fr) minmax(180px,2fr) minmax(130px,1.2fr) minmax(110px,1fr) 120px 150px" class:has-open=move || open.get().is_some()>
            <div class="panel lab-list">
                {move || match orders.get() {
                    None => view! { <p class="section muted">"Loading…"</p> }.into_any(),
                    Some(v) if v.is_empty() => view! { <Empty title="No orders yet" hint="Start a new order, or order what is running low."/> }.into_any(),
                    Some(v) => view! {
                        <div class="thead" aria-hidden="true"><span>"Order"</span><span>"Supplier"</span><span>"Made by"</span><span>"When"</span><span class="end">"Total"</span><span>"Status"</span></div>
                        <div class="list" role="list">
                            {v.into_iter().map(|o| {
                                let (id, id2) = (o.id.clone(), o.id.clone());
                                view! {
                                    <button class="li trow" role="listitem" class:sel=move || open.get().as_deref() == Some(id2.as_str()) on:click=move |_| open.set(Some(id.clone()))>
                                        <span class="grow">
                                            <strong>{o.order_no.clone()}</strong>
                                            <div class="sub side">{o.supplier_name.clone()}</div>
                                            <div class="sub side">{ago(o.created_at)}</div>
                                        </span>
                                        <span class="x">{o.supplier_name.clone()}</span>
                                        <span class="x">{o.created_by_name.clone()}</span>
                                        <span class="x">{ago(o.created_at)}</span>
                                        <span class="pair"><b class="end num">{rs(o.total)}</b>{status_badge(&o.status)}</span>
                                    </button>
                                }
                            }).collect_view()}
                        </div>
                    }.into_any(),
                }}
            </div>
            {move || open.get().map(|id| view! {
                <OrderPanel id=id close=Callback::new(move |_| open.set(None)) reload=reload
                    edit=Callback::new(move |x: (String, Start)| editing.set(Some((Some(x.0), x.1))))
                    receive=Callback::new(move |id: String| receiving.set(Some(id)))/>
            })}
        </div>
        {move || editing.get().map(|(id, start)| view! {
            <Editor id=id start=start on_close=Callback::new(move |made: Option<String>| {
                editing.set(None);
                if let Some(id) = made { load(); open.set(None); open.set(Some(id)); }
            })/>
        })}
        {move || receiving.get().map(|id| view! {
            <ReceiveSheet order=id on_close=Callback::new(move |done: bool| {
                receiving.set(None);
                if done { load(); let o = open.get_untracked(); open.set(None); open.set(o); }
            })/>
        })}
    }
}

#[component]
fn OrderPanel(id: String, close: Callback<()>, reload: Callback<()>, edit: Callback<(String, Start)>, receive: Callback<String>) -> impl IntoView {
    let detail = RwSignal::new(None::<Detail>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let cancelling = RwSignal::new(false);
    let reason = RwSignal::new(String::new());
    let id = StoredValue::new(id);
    let load = move || get(format!("/pharmacy/orders/{}", id.get_value()), detail, error);
    load();
    let act = move |what: &'static str, body: Value| {
        save(format!("/pharmacy/orders/{}/{what}", id.get_value()), body, busy, error, move |_| {
            cancelling.set(false);
            load();
            reload.run(());
        });
    };
    let approver = role(&["pharmacy_manager"]);
    view! {
        <div class="panel bill-panel">
            {move || detail.get().map(|d| {
                let o = d.order.clone();
                let status = o.status.clone();
                let start = Start {
                    supplier_id: Some(o.supplier_id.clone()),
                    lines: d.items.iter().map(|i| (i.medicine_id.clone(), i.name.clone(), i.pack_size, i.tax_rate, i.packs, i.cost_per_pack)).collect(),
                    notes: o.notes.clone().unwrap_or_default(),
                };
                let start = StoredValue::new(start);
                view! {
                    <div class="section spread">
                        <div><h2>{o.order_no.clone()}</h2><p class="muted">{o.supplier_name.clone().unwrap_or_default()}</p></div>
                        <div class="row">{status_badge(&o.status)}<button class="btn icon ghost" aria-label="Close" on:click=move |_| close.run(())><Icon name="close"/></button></div>
                    </div>
                    <ErrorNote error=error/>
                    <div class="table-wrap"><table class="grid">
                        <thead><tr><th>"Medicine"</th><th class="num">"Packs"</th><th class="num">"Cost a pack"</th><th class="num">"Came"</th></tr></thead>
                        <tbody>
                            {d.items.iter().map(|i| view! {
                                <tr><td><b>{i.name.clone()}</b><div class="sub">{format!("{} % GST", i.tax_rate)}</div></td><td class="num">{i.packs}</td>
                                    <td class="num">{rs(i.cost_per_pack)}</td><td class="num">{i.received_packs}</td></tr>
                            }).collect_view()}
                            <tr class="total-row"><td>"Total with GST"</td><td></td><td></td><td class="num">{rs(o.total)}</td></tr>
                        </tbody>
                    </table></div>
                    {o.notes.clone().map(|n| view! { <p class="section muted">{n}</p> })}
                    {o.approved_by_name.clone().filter(|_| status != "draft" && status != "waiting").map(|n| view! { <p class="section muted">{format!("Approved by {n}")}</p> })}
                    {o.cancel_reason.clone().map(|r| view! { <p class="section note-bad">{format!("Cancelled: {r}")}</p> })}
                    {(status == "waiting" && !approver).then(|| view! { <p class="section muted">"The pharmacy manager approves orders above "{rs(d.approval_above)}"."</p> })}
                    <Show when=move || cancelling.get()>
                        <div class="section reject-row">
                            <input class="input grow" placeholder="Why cancel" aria-label="Why cancel" prop:value=move || reason.get() on:input=move |ev| reason.set(event_target_value(&ev))/>
                            <button class="btn danger" disabled=move || busy.get() on:click=move |_| act("cancel", json!({"reason": reason.get_untracked()}))>"Cancel order"</button>
                        </div>
                    </Show>
                    <div class="section actions">
                        {matches!(status.as_str(), "draft" | "waiting" | "approved").then(|| view! {
                            <button class="btn danger" on:click=move |_| cancelling.update(|c| *c = !*c)>"Cancel…"</button>
                        })}
                        {(status == "draft").then(|| view! {
                            <button class="btn" on:click=move |_| edit.run((id.get_value(), start.get_value()))>"Change"</button>
                            <button class="btn primary" disabled=move || busy.get() on:click=move |_| act("submit", json!({}))>"Send"</button>
                        })}
                        {(status == "waiting" && approver).then(|| view! {
                            <button class="btn primary" disabled=move || busy.get() on:click=move |_| act("approve", json!({}))>"Approve"</button>
                        })}
                        {matches!(status.as_str(), "approved" | "partly_received").then(|| view! {
                            <button class="btn primary" on:click=move |_| receive.run(id.get_value())>"Receive goods"</button>
                        })}
                    </div>
                }
            })}
        </div>
    }
}

#[derive(Clone, Debug)]
struct EditLine {
    key: u64,
    medicine_id: String,
    name: String,
    pack_size: i64,
    tax_rate: i64,
    packs: RwSignal<String>,
    cost: RwSignal<String>,
}

impl EditLine {
    fn net(&self) -> i64 {
        self.packs.get().trim().parse::<i64>().unwrap_or(0) * parse_rupees(&self.cost.get()).unwrap_or(0)
    }
}

#[component]
fn Editor(id: Option<String>, start: Start, on_close: Callback<Option<String>>) -> impl IntoView {
    let suppliers = RwSignal::new(None::<Vec<Supplier>>);
    let error = RwSignal::new(None::<String>);
    get("/pharmacy/suppliers".into(), suppliers, error);
    let supplier = RwSignal::new(start.supplier_id.clone().unwrap_or_default());
    let notes = RwSignal::new(start.notes.clone());
    let busy = RwSignal::new(false);
    let find = RwSignal::new(String::new());
    let found = RwSignal::new(Vec::<Row>::new());
    let owner = StoredValue::new(Owner::current().expect("the sheet has an owner"));
    let make = move |medicine_id: String, name: String, pack_size: i64, tax_rate: i64, packs: i64, cost: i64| {
        let key = js_sys::Date::now() as u64 + medicine_id.len() as u64 * 7 + pack_size as u64;
        owner.with_value(|o| o.clone()).with(|| EditLine {
            key,
            medicine_id,
            name,
            pack_size,
            tax_rate,
            packs: RwSignal::new(if packs > 0 { packs.to_string() } else { String::new() }),
            cost: RwSignal::new(if cost > 0 { rs(cost).replace('₹', "") } else { String::new() }),
        })
    };
    let lines = RwSignal::new(start.lines.iter().cloned().map(|(m, n, p, t, k, c)| make(m, n, p, t, k, c)).collect::<Vec<_>>());
    // A suggestion does not know the GST rate: take it from the shelf.
    if lines.with_untracked(|l| l.iter().any(|x| x.tax_rate < 0)) {
        spawn_local(async move {
            if let Ok(s) = api::get::<Data<Shelf>>("/pharmacy/stock").await {
                lines.update(|l| {
                    for x in l.iter_mut().filter(|x| x.tax_rate < 0) {
                        x.tax_rate = s.data.rows.iter().find(|r| r.id == x.medicine_id).map(|r| r.tax_rate).unwrap_or(0);
                    }
                });
            }
        });
    }
    Effect::new(move |_| {
        if let Some(list) = suppliers.get()
            && supplier.get_untracked().is_empty()
        {
            supplier.set(list.first().map(|s| s.id.clone()).unwrap_or_default());
        }
    });
    let search = move |text: String| {
        find.set(text.clone());
        if text.trim().len() < 2 {
            found.set(vec![]);
            return;
        }
        spawn_local(async move {
            if let Ok(d) = api::get::<Data<Shelf>>(&format!("/pharmacy/stock?q={}", q(&text))).await
                && find.get_untracked() == text
            {
                found.set(d.data.rows.into_iter().take(8).collect());
            }
        });
    };
    let net = move || lines.with(|l| l.iter().map(EditLine::net).sum::<i64>());
    let gst = move || lines.with(|l| l.iter().map(|x| x.net() * x.tax_rate.max(0) / 100).sum::<i64>());
    let id = StoredValue::new(id);
    let send = move |and_send: bool| {
        let body = json!({
            "supplier_id": supplier.get_untracked(),
            "notes": notes.get_untracked(),
            "lines": lines.get_untracked().iter().map(|l| json!({
                "medicine_id": l.medicine_id, "packs": l.packs.get_untracked().trim().parse::<i64>().unwrap_or(0),
                "cost_per_pack": parse_rupees(&l.cost.get_untracked()).unwrap_or(-1),
            })).collect::<Vec<_>>(),
        });
        let url = match id.get_value() {
            Some(id) => format!("/pharmacy/orders/{id}"),
            None => "/pharmacy/orders".into(),
        };
        save(url, body, busy, error, move |v| {
            let made = v["id"].as_str().unwrap_or_default().to_string();
            if and_send {
                save(format!("/pharmacy/orders/{made}/submit"), json!({}), busy, error, move |_| on_close.run(Some(made)));
            } else {
                on_close.run(Some(made));
            }
        });
    };
    view! {
        <Sheet title=if id.get_value().is_some() { "Change order" } else { "New order" } on_close=Callback::new(move |_| on_close.run(None))>
            <div class="sheet-body wide">
                <ErrorNote error=error/>
                <div class="fields">
                    <div class="field"><label for="po-sup">"Supplier"</label>
                        <select id="po-sup" class="input" on:change=move |ev| supplier.set(event_target_value(&ev))>
                            {move || suppliers.get().unwrap_or_default().into_iter().map(|s| {
                                let id = s.id.clone();
                                view! { <option value=s.id.clone() selected=move || supplier.get() == id>{s.name.clone()}</option> }
                            }).collect_view()}
                        </select></div>
                    <div class="field"><label for="po-notes">"Note for the supplier"</label>
                        <input id="po-notes" class="input" autocomplete="off" prop:value=move || notes.get() on:input=move |ev| notes.set(event_target_value(&ev))/></div>
                </div>
                <div class="table-wrap"><table class="grid gr-lines">
                    <thead><tr><th>"Medicine"</th><th class="num">"Packs"</th><th class="num">"Cost / pack"</th><th class="num">"GST"</th><th class="num">"Amount"</th><th></th></tr></thead>
                    <tbody>
                        <For each=move || lines.get() key=|l| l.key let:l>
                            {
                                let key = l.key;
                                let (packs, cost) = (l.packs, l.cost);
                                let l2 = l.clone();
                                view! {
                                    <tr>
                                        <td><b>{l.name.clone()}</b><div class="sub">{format!("pack of {}", l.pack_size)}</div></td>
                                        <td class="num"><input class="input" inputmode="numeric" aria-label="Packs" autocomplete="off" prop:value=move || packs.get() on:input=move |ev| packs.set(event_target_value(&ev))/></td>
                                        <td class="num"><input class="input" inputmode="decimal" aria-label="Cost per pack" autocomplete="off" prop:value=move || cost.get() on:input=move |ev| cost.set(event_target_value(&ev))/></td>
                                        <td class="num">{move || lines.with(|v| v.iter().find(|x| x.key == key).map(|x| format!("{}%", x.tax_rate.max(0))).unwrap_or_default())}</td>
                                        <td class="num">{move || rs(l2.net())}</td>
                                        <td><button class="btn icon ghost" aria-label="Remove" on:click=move |_| lines.update(|v| v.retain(|x| x.key != key))><Icon name="close"/></button></td>
                                    </tr>
                                }
                            }
                        </For>
                    </tbody>
                </table></div>
                <div class="picker">
                    <input class="input" type="search" placeholder="Add a medicine to order" aria-label="Add a medicine" autocomplete="off"
                        prop:value=move || find.get() on:input=move |ev| search(event_target_value(&ev))/>
                    <Show when=move || !found.with(Vec::is_empty)>
                        <div class="list picks" role="listbox">
                            {move || found.get().into_iter().map(|m| {
                                let m2 = m.clone();
                                view! { <button class="li" role="option" on:click=move |_| {
                                    let m = m2.clone();
                                    if !lines.with_untracked(|l| l.iter().any(|x| x.medicine_id == m.id)) {
                                        let line = make(m.id.clone(), m.name.clone(), m.pack_size, m.tax_rate, 0, 0);
                                        lines.update(|l| l.push(line));
                                    }
                                    find.set(String::new());
                                    found.set(vec![]);
                                }>
                                    <span class="grow">{m.name.clone()}</span><span class="muted small">{format!("{} of {}, {} on shelf", pack_word(&m.form), m.pack_size, m.on_shelf)}</span></button> }
                            }).collect_view()}
                        </div>
                    </Show>
                </div>
                <div class="stock-sum">
                    <span><b>{move || rs(net())}</b>" before GST"</span>
                    <span><b>{move || rs(gst())}</b>" GST"</span>
                    <span><b>{move || rs(net() + gst())}</b>" order total"</span>
                </div>
            </div>
            <div class="sheet-foot">
                <button class="btn" disabled=move || busy.get() || lines.with(Vec::is_empty) on:click=move |_| send(false)>"Save draft"</button>
                <button class="btn primary" disabled=move || busy.get() || lines.with(Vec::is_empty) on:click=move |_| send(true)>"Save and send"</button>
            </div>
        </Sheet>
    }
}
