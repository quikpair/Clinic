//! Pharmacy stock (mock-up docs/mockups/pharmacy-stock.html, port step 7a): what is on the shelf, receiving goods
//! from a supplier's bill, corrections with a reason, expiring batches, suppliers (what we owe, paying, returns).
//! Quantities are units (a tablet); prices on bills are per pack, as on the strip.

use super::settings::{Sheet, save};
use crate::api::{self, Data, q};
use crate::app::Ctx;
use crate::util::ago;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Icon, initials, parse_rupees, rs};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(crate) struct Row {
    pub(crate) id: String,
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) generic_name: Option<String>,
    pub(crate) form: String,
    pub(crate) pack_size: i64,
    pub(crate) unit: String,
    pub(crate) schedule: String,
    pub(crate) tax_rate: i64,
    pub(crate) reorder_level: i64,
    #[serde(default)]
    refill_to: Option<i64>,
    #[serde(default)]
    hsn_code: Option<String>,
    #[serde(default)]
    default_mrp: Option<i64>,
    pub(crate) on_shelf: i64,
    pub(crate) set_aside: i64,
    #[serde(default)]
    expired: i64,
    pub(crate) mrp: i64,
    #[serde(default)]
    pub(crate) next_batch: Option<String>,
    #[serde(default)]
    pub(crate) next_expiry: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(crate) struct Shelf {
    pub(crate) rows: Vec<Row>,
    medicines: i64,
    low: i64,
    expiring: i64,
    value_cost: i64,
    value_mrp: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Batch {
    id: String,
    batch_no: String,
    expiry_date: String,
    mrp: i64,
    purchase_price: i64,
    status: String,
    #[serde(default)]
    supplier_id: Option<String>,
    #[serde(default)]
    supplier_name: Option<String>,
    available: i64,
    damaged: i64,
    quarantine: i64,
    #[serde(default)]
    reserved: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Movement {
    id: String,
    batch_no: String,
    #[serde(rename = "type")]
    kind: String,
    bucket: String,
    quantity: i64,
    #[serde(default)]
    reason: Option<String>,
    /// For corrections, which one (damage, count…).
    #[serde(default)]
    reference_type: Option<String>,
    #[serde(default)]
    user_name: Option<String>,
    created_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct MedicineStock {
    medicine: Row,
    #[serde(default)]
    barcodes: Vec<String>,
    batches: Vec<Batch>,
    movements: Vec<Movement>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(crate) struct Supplier {
    pub(crate) id: String,
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) gstin: Option<String>,
    #[serde(default)]
    pub(crate) phone: Option<String>,
    #[serde(default)]
    address: Option<String>,
    pub(crate) owed: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Entry {
    id: String,
    kind: String,
    #[serde(default)]
    reference_no: Option<String>,
    amount: i64,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    entry_date: String,
    balance: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Account {
    supplier: Supplier,
    entries: Vec<Entry>,
    ageing: [i64; 4],
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Receipt {
    id: String,
    receipt_no: String,
    supplier_name: String,
    bill_no: String,
    bill_date: String,
    total: i64,
    lines: i64,
    #[serde(default)]
    received_by: Option<String>,
    created_at: i64,
}

pub(crate) fn role(roles: &[&str]) -> bool {
    expect_context::<Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.is(roles)))
}

/// Pays suppliers and sends goods back.
fn manager() -> bool {
    role(&["pharmacy_manager", "purchase_officer"])
}

fn today() -> String {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(js_sys::Date::now() + 19_800_000.0));
    format!("{:04}-{:02}-{:02}", d.get_utc_full_year(), d.get_utc_month() + 1, d.get_utc_date())
}

/// "Nov 2027" from `2027-11-30`.
pub(crate) fn month(day: &str) -> String {
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let m: usize = day.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
    format!("{} {}", M[m.clamp(1, 12) - 1], day.get(..4).unwrap_or(""))
}

/// Expires within 90 days (as the server counts it).
fn soon(day: &str) -> bool {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(js_sys::Date::now() + 19_800_000.0 + 90.0 * 86_400_000.0));
    day <= format!("{:04}-{:02}-{:02}", d.get_utc_full_year(), d.get_utc_month() + 1, d.get_utc_date()).as_str()
}

pub(crate) fn get<T: for<'de> Deserialize<'de> + Send + Sync + 'static>(url: String, into: RwSignal<Option<T>>, error: RwSignal<Option<String>>) {
    // Also called after an async save, where there is no reactive owner to read the context from.
    let ctx = use_context::<Ctx>();
    spawn_local(async move {
        match api::get::<Data<T>>(&url).await {
            Ok(d) => into.set(Some(d.data)),
            Err(e) => {
                if let Some(c) = ctx {
                    c.check(&e);
                }
                error.set(Some(e));
            }
        }
    });
}

#[component]
pub fn Stock() -> impl IntoView {
    let tab = RwSignal::new("all".to_string());
    let search = RwSignal::new(String::new());
    let shelf = RwSignal::new(None::<Shelf>);
    let error = RwSignal::new(None::<String>);
    let open = RwSignal::new(None::<String>);
    let receiving = RwSignal::new(false);
    let adding = RwSignal::new(false);
    let transfers = RwSignal::new(None::<super::transfers::List>);
    let load_transfers = move || get("/pharmacy/transfers".into(), transfers, error);
    load_transfers();
    let central = RwSignal::new(None::<super::central::Overview>);
    let load_central = move || get("/pharmacy/central".into(), central, error);
    load_central();
    let load = move || {
        let t = tab.get_untracked();
        if ["all", "low", "expiring"].contains(&t.as_str()) {
            get(format!("/pharmacy/stock?filter={t}&q={}", q(&search.get_untracked())), shelf, error);
        }
    };
    Effect::new(move |_| {
        tab.track();
        load();
    });
    let reload = Callback::new(move |_| load());
    let tabs = move || {
        let s = shelf.get();
        let n = |f: fn(&Shelf) -> i64| s.as_ref().map(f).unwrap_or(0);
        let moving = transfers.get().filter(|t| t.useful()).map(|t| ("transfers", "Transfers", t.to_do));
        let mut all = vec![
            ("all", "On the shelf", 0),
            ("low", "Low", n(|s| s.low)),
            ("expiring", "Expiring", n(|s| s.expiring)),
            ("orders", "Orders", 0),
            ("suppliers", "Suppliers", 0),
            ("received", "Received", 0),
        ];
        if central.with(|c| c.as_ref().is_some_and(|c| c.useful())) {
            all.insert(4, ("central", "Central store", 0));
        }
        if let Some(m) = moving {
            all.insert(4, m);
        }
        all
    };
    view! {
        <div class="page">
            <div class="tabs" role="radiogroup" aria-label="Show">
                {move || tabs().into_iter().map(|(key, label, count)| view! {
                    <button class="tab" role="radio" aria-checked=move || (tab.get() == key).to_string() class:on=move || tab.get() == key
                        on:click=move |_| { open.set(None); if key == "central" { load_central(); } tab.set(key.into()); }>{label}{(count > 0).then(|| view! { <span class="count">{count}</span> })}</button>
                }).collect_view()}
            </div>
            <div class="toolbar">
                <input class="input grow" type="search" placeholder="Search medicine, generic name, code or barcode" aria-label="Search medicines"
                    prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))
                    on:keydown=move |ev| if ev.key() == "Enter" { if !["all", "low", "expiring"].contains(&tab.get_untracked().as_str()) { tab.set("all".into()); } load(); }/>
                <button class="btn" on:click=move |_| adding.set(true)><Icon name="plus"/>"Medicine"</button>
                <button class="btn primary" on:click=move |_| receiving.set(true)>"Receive goods"</button>
            </div>
            <ErrorNote error=error/>
            {move || match tab.get().as_str() {
                "suppliers" => view! { <Suppliers/> }.into_any(),
                "orders" => view! { <super::orders::Orders/> }.into_any(),
                "received" => view! { <Received/> }.into_any(),
                "central" => view! { <super::central::CentralStore data=central reload=Callback::new(move |_| { load_central(); load_transfers(); })/> }.into_any(),
                "transfers" => view! { <super::transfers::Transfers list=transfers reload=Callback::new(move |_| load_transfers())/> }.into_any(),
                _ => view! {
                    {move || shelf.get().map(|s| view! {
                        <dl class="strip">
                            <div><dt>"Medicines"</dt><dd class="num">{s.medicines}</dd></div>
                            <div><dt>"Value at cost"</dt><dd class="num">{rs(s.value_cost)}</dd></div>
                            <div><dt>"Value at MRP"</dt><dd class="num">{rs(s.value_mrp)}</dd></div>
                            <div><dt>"Running low"</dt><dd class="num" class:bad={s.low > 0}>{s.low}</dd></div>
                        </dl>
                    })}
                    <div class="lab-split" style="--cols:minmax(200px,2.2fr) minmax(130px,1.2fr) 80px 84px minmax(110px,1fr) 100px 110px 130px;--cols-m:minmax(180px,2fr) 80px 110px 100px 130px" class:has-open=move || open.get().is_some()>
                        <div class="panel lab-list">
                            {move || match shelf.get() {
                                None => view! { <p class="section muted">"Loading…"</p> }.into_any(),
                                Some(s) if s.rows.is_empty() => view! { <Empty title="Nothing here" hint="Add a medicine, then receive goods from the supplier's bill."/> }.into_any(),
                                Some(s) => view! {
                                    <div class="thead" aria-hidden="true"><span>"Medicine"</span><span class="lg">"Pack"</span><span class="end">"On shelf"</span><span class="end lg">"Reorder at"</span><span class="lg">"Next batch"</span><span>"Expires"</span><span class="end">"MRP each"</span><span>"Status"</span></div>
                                    <div class="list" role="list">
                                        {s.rows.into_iter().map(|r| {
                                            let (id, id2) = (r.id.clone(), r.id.clone());
                                            let low = r.on_shelf <= r.reorder_level;
                                            let expiring = r.next_expiry.as_deref().is_some_and(soon);
                                            view! {
                                                <button class="li trow" role="listitem" class:sel=move || open.get().as_deref() == Some(id2.as_str()) on:click=move |_| open.set(Some(id.clone()))>
                                                    <span class="grow">
                                                        <strong>{r.name.clone()}</strong>
                                                        <div class="sub side">{format!("{} on shelf, {} of {}", r.on_shelf, pack_word(&r.form), r.pack_size)}</div>
                                                    </span>
                                                    <span class="x lg">{format!("{} of {}", crate::util::cap(pack_word(&r.form)), r.pack_size)}</span>
                                                    <b class="x end num">{r.on_shelf}</b>
                                                    <span class="x end num lg">{r.reorder_level}</span>
                                                    <span class="x mono lg">{r.next_batch.clone().unwrap_or_else(|| "—".into())}</span>
                                                    <span class="x">{r.next_expiry.as_deref().map(month)}</span>
                                                    <span class="x end num">{(r.mrp > 0).then(|| rs(r.mrp))}</span>
                                                    <span class="tags">
                                                    {(r.expired > 0).then(|| view! { <Badge tone="bad">{format!("{} expired", r.expired)}</Badge> })}
                                                    {if r.on_shelf == 0 {
                                                        view! { <Badge tone="bad">"Out"</Badge> }.into_any()
                                                    } else if low {
                                                        view! { <Badge tone="warn">"Low"</Badge> }.into_any()
                                                    } else if expiring {
                                                        view! { <Badge tone="warn">"Expiring"</Badge> }.into_any()
                                                    } else {
                                                        ().into_any()
                                                    }}
                                                    </span>
                                                </button>
                                            }
                                        }).collect_view()}
                                    </div>
                                }.into_any(),
                            }}
                        </div>
                        {move || open.get().map(|id| view! { <MedicinePanel id=id close=Callback::new(move |_| open.set(None)) reload=reload/> })}
                    </div>
                }.into_any(),
            }}
            <Show when=move || receiving.get()>
                <ReceiveSheet on_close=Callback::new(move |done: bool| { receiving.set(false); if done { load(); } })/>
            </Show>
            <Show when=move || adding.get()>
                <AddMedicine on_close=Callback::new(move |made: Option<String>| {
                    adding.set(false);
                    if let Some(id) = made { tab.set("all".into()); load(); open.set(Some(id)); }
                })/>
            </Show>
        </div>
    }
}

pub(crate) fn pack_word(form: &str) -> &'static str {
    match form {
        "tablet" | "capsule" => "strip",
        "syrup" | "suspension" | "drops" => "bottle",
        "sachet" => "box",
        _ => "pack",
    }
}

fn kind_text(kind: &str, action: Option<&str>, bucket: &str, qty: i64) -> String {
    let what = match kind {
        "purchase_receipt" => "Received",
        "purchase_return" => "Returned to supplier",
        "sale" => "Sold",
        "dispense" => "Given on prescription",
        "sale_return" => "Returned by patient",
        "expiry" => "Expired, written off",
        "transfer_out" => "Sent to another clinic",
        "transfer_in" => "Came from another clinic",
        "opening" | "opening_stock" => "Opening stock",
        "reserve" => "Kept aside for a prescription",
        "release" => "Put back from a prescription",
        _ => match action {
            Some("damage") => "Damaged",
            Some("quarantine") => "Quarantined",
            Some("release") => "Out of quarantine",
            Some("write_off") => "Damaged, written off",
            Some("count") if qty > 0 => "Stock count: more",
            Some("count") => "Stock count: fewer",
            _ => "Corrected",
        },
    };
    // Corrections move units between the shelf and the side piles; say which side this line is.
    let place = match bucket {
        "available" if kind == "adjustment" => ", shelf",
        "available" => "",
        "damaged" => ", damaged pile",
        "quarantine" => ", quarantine",
        _ => ", kept aside",
    };
    format!("{what}{place}")
}

#[component]
fn MedicinePanel(id: String, close: Callback<()>, reload: Callback<()>) -> impl IntoView {
    let id = StoredValue::new(id);
    let data = RwSignal::new(None::<MedicineStock>);
    let error = RwSignal::new(None::<String>);
    let fixing = RwSignal::new(None::<Batch>);
    // Some((reorder at, fill up to)) while this clinic's level is being changed.
    let level = RwSignal::new(None::<(String, String)>);
    let busy = RwSignal::new(false);
    let changing = RwSignal::new(false);
    let stop = move |_| {
        let sure = window().confirm_with_message("Take this medicine off the list? Old bills and prescriptions keep it.").unwrap_or(false);
        if sure {
            save(format!("/pharmacy/catalog/{}/stop", id.get_value()), json!({}), busy, error, move |_| {
                reload.run(());
                close.run(());
            });
        }
    };
    let load = move || get(format!("/pharmacy/stock/{}", id.get_value()), data, error);
    let code = RwSignal::new(String::new());
    let save_codes = move |list: Vec<String>| {
        super::settings::save(format!("/pharmacy/stock/{}/barcodes", id.get_value()), json!({"barcodes": list}), busy, error, move |_| {
            code.set(String::new());
            load();
        });
    };
    let add_code = move || {
        let c = code.get_untracked().trim().to_owned();
        if !c.is_empty() && !busy.get_untracked() {
            let mut list = data.with_untracked(|d| d.as_ref().map(|d| d.barcodes.clone()).unwrap_or_default());
            list.push(c);
            save_codes(list);
        }
    };
    let save_level = move || {
        let Some((at, to)) = level.get_untracked() else { return };
        let n = |s: &str| s.trim().parse::<i64>().unwrap_or(-1);
        let body = json!({"reorder_level": n(&at), "refill_to": (!to.trim().is_empty()).then(|| n(&to))});
        super::settings::save(format!("/pharmacy/stock/{}/level", id.get_value()), body, busy, error, move |_| {
            level.set(None);
            load();
            reload.run(());
        });
    };
    Effect::new(move |_| {
        id.get_value();
        load();
    });
    view! {
        <div class="panel lab-order">
            <button class="btn small ghost only-phone" on:click=move |_| close.run(())><Icon name="back"/>"All medicines"</button>
            {move || changing.get().then(|| data.get_untracked()).flatten().map(|d| view! {
                <AddMedicine change=d.medicine on_close=Callback::new(move |done: Option<String>| { changing.set(false); if done.is_some() { load(); reload.run(()); } })/>
            })}
            <ErrorNote error=error/>
            {move || data.get().map(|d| {
                let m = d.medicine.clone();
                view! {
                    <div class="section">
                        <div class="spread">
                            <div>
                                <h2>{m.name.clone()}</h2>
                                <p class="muted">{format!("{}{}, {} of {} {}, GST {}%, {}",
                                    m.generic_name.clone().map(|g| format!("{g}, ")).unwrap_or_default(), m.form, pack_word(&m.form), m.pack_size, m.unit,
                                    m.tax_rate, if m.schedule == "otc" { "OTC".to_string() } else { format!("Schedule {}", m.schedule.to_uppercase()) })}</p>
                                <button class="btn small" on:click=move |_| changing.set(true)>"Change"</button>
                                {(d.batches.is_empty()).then(|| view! { <button class="btn small ghost" disabled=move || busy.get() on:click=stop>"Take off the list"</button> })}
                            </div>
                            <div class="stock-big"><b>{m.on_shelf}</b><span>{format!("on shelf, reorder at {}{}", m.reorder_level, m.refill_to.map(|r| format!(", up to {r}")).unwrap_or_default())}</span>
                                <button class="btn small ghost" on:click=move |_| level.update(|l| *l = if l.is_some() { None } else { Some((m.reorder_level.to_string(), m.refill_to.map(|r| r.to_string()).unwrap_or_default())) })>"Change level"</button></div>
                        </div>
                        <Show when=move || level.with(Option::is_some)>
                            <div class="inline-form">
                                <label class="inline-field">"Reorder at"<input class="input" inputmode="numeric" autocomplete="off" prop:value=move || level.get().map(|l| l.0).unwrap_or_default()
                                    on:input=move |ev| level.update(|l| if let Some(l) = l { l.0 = event_target_value(&ev) })/></label>
                                <label class="inline-field">"Fill up to"<input class="input" inputmode="numeric" autocomplete="off" placeholder="twice that" prop:value=move || level.get().map(|l| l.1).unwrap_or_default()
                                    on:input=move |ev| level.update(|l| if let Some(l) = l { l.1 = event_target_value(&ev) })/></label>
                                <button class="btn small primary" disabled=move || busy.get() on:click=move |_| save_level()>"Save"</button>
                            </div>
                            <p class="muted small">"Units, for this clinic only."</p>
                        </Show>
                        {(m.set_aside > 0).then(|| view! { <p class="muted small">{format!("{} set aside (damaged or quarantine)", m.set_aside)}</p> })}
                    </div>
                    <div class="section">
                        <h3>"Barcodes"</h3>
                        <div class="tags">
                            {d.barcodes.iter().map(|b| {
                                let left: Vec<String> = d.barcodes.iter().filter(|x| *x != b).cloned().collect();
                                view! { <span class="tag">{b.clone()}<button class="tag-x" aria-label=format!("Remove barcode {b}") on:click=move |_| save_codes(left.clone())>"×"</button></span> }
                            }).collect_view()}
                        </div>
                        <div class="inline-form">
                            <input class="input" placeholder="Scan or type the barcode on the pack" aria-label="New barcode" autocomplete="off" prop:value=move || code.get()
                                on:input=move |ev| code.set(event_target_value(&ev)) on:keydown=move |ev| if ev.key() == "Enter" { add_code(); }/>
                            <button class="btn small" disabled=move || busy.get() || code.get().trim().is_empty() on:click=move |_| add_code()>"Add"</button>
                        </div>
                    </div>
                    <div class="section">
                        <h3>"Batches"</h3>
                        {if d.batches.is_empty() {
                            view! { <p class="muted">"No batches. Receive goods to bring this medicine in."</p> }.into_any()
                        } else {
                            view! {
                                <div class="table-wrap"><table class="grid">
                                    <thead><tr><th>"Batch"</th><th>"Expiry"</th><th class="num">"On shelf"</th><th class="num hide-sm">"Damaged"</th><th class="num hide-sm">"Quarantine"</th><th class="num hide-sm">"Cost / unit"</th><th class="num hide-sm">"MRP / unit"</th><th></th></tr></thead>
                                    <tbody>
                                        {d.batches.into_iter().map(|b| {
                                            let b2 = b.clone();
                                            let expired = b.expiry_date <= today();
                                            view! {
                                                <tr>
                                                    <td><span class="mono">{b.batch_no.clone()}</span><div class="sub">{b.supplier_name.clone().unwrap_or_default()}</div></td>
                                                    <td>{if expired {
                                                        view! { <Badge tone="bad">{format!("Expired {}", month(&b.expiry_date))}</Badge> }.into_any()
                                                    } else if soon(&b.expiry_date) {
                                                        view! { <Badge tone="warn">{month(&b.expiry_date)}</Badge> }.into_any()
                                                    } else {
                                                        view! { <span>{month(&b.expiry_date)}</span> }.into_any()
                                                    }}</td>
                                                    <td class="num">{b.available}{(b.reserved > 0).then(|| view! { <div class="sub">{format!("+ {} kept aside", b.reserved)}</div> })}</td>
                                                    <td class="num hide-sm">{b.damaged}</td>
                                                    <td class="num hide-sm">{b.quarantine}</td>
                                                    <td class="num hide-sm">{rs(b.purchase_price)}</td>
                                                    <td class="num hide-sm">{rs(b.mrp)}</td>
                                                    <td class="num"><button class="btn small" on:click=move |_| fixing.set(Some(b2.clone()))>"Correct…"</button></td>
                                                </tr>
                                            }
                                        }).collect_view()}
                                    </tbody>
                                </table></div>
                            }.into_any()
                        }}
                        {move || fixing.get().map(|b| view! {
                            <Correct batch=b close=Callback::new(move |done: bool| { fixing.set(None); if done { load(); reload.run(()); } })/>
                        })}
                    </div>
                    <div class="section">
                        <h3>"Movements"</h3>
                        {if d.movements.is_empty() {
                            view! { <p class="muted">"Nothing yet."</p> }.into_any()
                        } else {
                            view! {
                                <ul class="moves">
                                    {d.movements.into_iter().map(|mv| view! {
                                        <li>
                                            <span class="grow">
                                                <b>{kind_text(&mv.kind, mv.reference_type.as_deref(), &mv.bucket, mv.quantity)}</b>
                                                <span class="muted">{format!(", {}", mv.batch_no)}</span>
                                                <div class="sub">{format!("{}{}{}", ago(mv.created_at), mv.user_name.clone().map(|u| format!(", {u}")).unwrap_or_default(), mv.reason.clone().map(|r| format!(", {r}")).unwrap_or_default())}</div>
                                            </span>
                                            <b class=if mv.quantity < 0 { "neg" } else { "pos" }>{if mv.quantity > 0 { format!("+{}", mv.quantity) } else { mv.quantity.to_string() }}</b>
                                        </li>
                                    }).collect_view()}
                                </ul>
                            }.into_any()
                        }}
                    </div>
                }
            })}
        </div>
    }
}

/// Correct one batch: damaged, quarantine, release, count, write off, expired; managers can also send it back.
#[component]
fn Correct(batch: Batch, close: Callback<bool>) -> impl IntoView {
    let can_return = manager() && batch.supplier_id.is_some();
    // An expired batch is there to be taken off the shelf, all of it.
    let gone = batch.expiry_date <= today() && batch.available > 0;
    let action = RwSignal::new(if gone { "expired" } else { "damage" }.to_string());
    let qty = RwSignal::new(if gone { batch.available.to_string() } else { String::new() });
    let b = StoredValue::new(batch);
    let fewer = RwSignal::new(true);
    let reason = RwSignal::new(if gone { "Expired".to_string() } else { String::new() });
    let from = RwSignal::new("available".to_string());
    let note = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let go = move |_| {
        let Ok(n) = qty.get_untracked().trim().parse::<i64>() else {
            error.set(Some("Give how many units".into()));
            return;
        };
        let b = b.get_value();
        let done = move |_| close.run(true);
        if action.get_untracked() == "return" {
            let body = json!({"credit_note_no": note.get_untracked(), "reason": reason.get_untracked(),
                "lines": [{"batch_id": b.id, "from": from.get_untracked(), "qty": n}]});
            save(format!("/pharmacy/suppliers/{}/return", b.supplier_id.unwrap_or_default()), body, busy, error, done);
        } else {
            let a = action.get_untracked();
            let n = if a == "count" && fewer.get_untracked() { -n } else { n };
            save("/pharmacy/stock/adjust".into(), json!({"batch_id": b.id, "action": a, "qty": n, "reason": reason.get_untracked()}), busy, error, done);
        }
    };
    view! {
        <div class="correct">
            <div class="spread"><h3>{move || format!("Correct batch {}", b.with_value(|b| b.batch_no.clone()))}</h3>
                <button class="btn icon ghost" aria-label="Close" on:click=move |_| close.run(false)><Icon name="close"/></button></div>
            <ErrorNote error=error/>
            <div class="fields">
                <div class="field"><label for="st-act">"What happened"</label>
                    <select id="st-act" class="input" on:change=move |ev| action.set(event_target_value(&ev))>
                        <option value="damage">"Damaged — set aside"</option>
                        <option value="quarantine">"Quarantine — hold back"</option>
                        <option value="release">"Release from quarantine"</option>
                        <option value="count">"Stock count differs"</option>
                        <option value="write_off">"Write off damaged"</option>
                        <option value="expired" selected=gone>"Write off expired"</option>
                        {can_return.then(|| view! { <option value="return">"Return to supplier"</option> })}
                    </select></div>
                <div class="field"><label for="st-qty">"Units"</label>
                    <input id="st-qty" class="input" inputmode="numeric" autocomplete="off" prop:value=move || qty.get() on:input=move |ev| qty.set(event_target_value(&ev))/></div>
            </div>
            <Show when=move || action.get() == "count">
                <div class="chips" role="radiogroup" aria-label="Count">
                    <button class="chip" role="radio" aria-checked=move || fewer.get().to_string() class:on=move || fewer.get() on:click=move |_| fewer.set(true)>"Fewer than shown"</button>
                    <button class="chip" role="radio" aria-checked=move || (!fewer.get()).to_string() class:on=move || !fewer.get() on:click=move |_| fewer.set(false)>"More than shown"</button>
                </div>
            </Show>
            <Show when=move || action.get() == "return">
                <div class="fields">
                    <div class="field"><label for="st-from">"From"</label>
                        <select id="st-from" class="input" on:change=move |ev| from.set(event_target_value(&ev))>
                            <option value="available">"The shelf"</option><option value="damaged">"Damaged"</option><option value="quarantine">"Quarantine"</option>
                        </select></div>
                    <div class="field"><label for="st-cn">"Their credit note no."</label>
                        <input id="st-cn" class="input" autocomplete="off" prop:value=move || note.get() on:input=move |ev| note.set(event_target_value(&ev))/></div>
                </div>
            </Show>
            <div class="field"><label for="st-why">"Why"</label>
                <input id="st-why" class="input" placeholder="e.g. Strip torn" autocomplete="off" prop:value=move || reason.get() on:input=move |ev| reason.set(event_target_value(&ev))/></div>
            <div class="row-end"><button class="btn primary" disabled=move || busy.get() on:click=go>"Save"</button></div>
        </div>
    }
}

/// One medicine on the supplier's bill; each field keeps its own state so typing never redraws the row.
#[derive(Clone)]
struct Line {
    key: u64,
    medicine: Row,
    batch: RwSignal<String>,
    expiry: RwSignal<String>,
    packs: RwSignal<String>,
    free: RwSignal<String>,
    cost: RwSignal<String>,
    mrp: RwSignal<String>,
}

impl Line {
    fn packs(&self) -> i64 {
        self.packs.get().trim().parse().unwrap_or(0)
    }
    fn cost(&self) -> i64 {
        parse_rupees(&self.cost.get()).unwrap_or(0)
    }
    fn net(&self) -> i64 {
        self.cost() * self.packs()
    }
}

fn cell(sig: RwSignal<String>, label: &'static str, kind: &'static str, mode: &'static str) -> impl IntoView {
    view! { <input class="input" type=kind inputmode=mode aria-label=label autocomplete="off" prop:value=move || sig.get() on:input=move |ev| sig.set(event_target_value(&ev))/> }
}

/// `order`: goods that came against an approved purchase order — its supplier and what is still to come are filled in.
#[component]
pub(crate) fn ReceiveSheet(on_close: Callback<bool>, #[prop(optional)] order: Option<String>) -> impl IntoView {
    let suppliers = RwSignal::new(None::<Vec<Supplier>>);
    let error = RwSignal::new(None::<String>);
    get("/pharmacy/suppliers".into(), suppliers, error);
    let supplier = RwSignal::new(String::new());
    let new_supplier = RwSignal::new(String::new());
    let bill_no = RwSignal::new(String::new());
    let bill_date = RwSignal::new(today());
    let lines = RwSignal::new(Vec::<Line>::new());
    let owner = StoredValue::new(Owner::current().expect("the sheet has an owner"));
    let find = RwSignal::new(String::new());
    let found = RwSignal::new(Vec::<Row>::new());
    let busy = RwSignal::new(false);
    let done = RwSignal::new(None::<Value>);
    Effect::new(move |_| {
        if let Some(list) = suppliers.get()
            && supplier.get_untracked().is_empty()
        {
            supplier.set(list.first().map(|s| s.id.clone()).unwrap_or_else(|| "new".into()));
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
    let add = move |m: Row| {
        let mrp = rs(m.mrp * m.pack_size).replace('₹', "");
        let key = js_sys::Date::now() as u64 + lines.with_untracked(Vec::len) as u64;
        // The fields belong to the sheet, not to the search list that the click came from.
        let line = owner.with_value(|o| o.clone()).with(|| {
            let e = || RwSignal::new(String::new());
            Line { key, medicine: m, batch: e(), expiry: e(), packs: e(), free: e(), cost: e(), mrp: RwSignal::new(mrp) }
        });
        lines.update(|l| l.push(line));
        find.set(String::new());
        found.set(vec![]);
    };
    let order_no = RwSignal::new(None::<String>);
    if let Some(id) = order.clone() {
        spawn_local(async move {
            let (Ok(o), Ok(shelf)) = (api::get::<Data<Value>>(&format!("/pharmacy/orders/{id}")).await, api::get::<Data<Shelf>>("/pharmacy/stock").await)
            else {
                error.set(Some("Could not load the order".into()));
                return;
            };
            let o = o.data;
            order_no.set(o["order_no"].as_str().map(str::to_owned));
            supplier.set(o["supplier_id"].as_str().unwrap_or_default().to_owned());
            for it in o["items"].as_array().cloned().unwrap_or_default() {
                let left = it["packs"].as_i64().unwrap_or(0) - it["received_packs"].as_i64().unwrap_or(0);
                let Some(m) = shelf.data.rows.iter().find(|r| Some(r.id.as_str()) == it["medicine_id"].as_str()).cloned() else { continue };
                if left <= 0 {
                    continue;
                }
                let mrp = rs(m.mrp * m.pack_size).replace('₹', "");
                let cost = rs(it["cost_per_pack"].as_i64().unwrap_or(0)).replace('₹', "");
                let key = js_sys::Date::now() as u64 + lines.with_untracked(Vec::len) as u64;
                let line = owner.with_value(|o| o.clone()).with(|| {
                    let e = || RwSignal::new(String::new());
                    Line {
                        key,
                        medicine: m,
                        batch: e(),
                        expiry: e(),
                        packs: RwSignal::new(left.to_string()),
                        free: e(),
                        cost: RwSignal::new(cost),
                        mrp: RwSignal::new(mrp),
                    }
                });
                lines.update(|l| l.push(line));
            }
        });
    }
    let order_id = StoredValue::new(order);
    let subtotal = move || lines.with(|l| l.iter().map(Line::net).sum::<i64>());
    let gst = move || lines.with(|l| l.iter().map(|x| x.net() * x.medicine.tax_rate / 100).sum::<i64>());
    let receive = move |_| {
        let body_lines: Vec<Value> = lines
            .get_untracked()
            .iter()
            .map(|l| {
                json!({
                    "medicine_id": l.medicine.id, "batch_no": l.batch.get_untracked(), "expiry": l.expiry.get_untracked(), "packs": l.packs(),
                    "free_packs": l.free.get_untracked().trim().parse::<i64>().unwrap_or(0), "cost_per_pack": l.cost(), "mrp_per_pack": parse_rupees(&l.mrp.get_untracked()).unwrap_or(0),
                })
            })
            .collect();
        let post = move |supplier_id: String| {
            let body = json!({"supplier_id": supplier_id, "bill_no": bill_no.get_untracked(), "bill_date": bill_date.get_untracked(), "lines": body_lines, "purchase_order_id": order_id.get_value()});
            save("/pharmacy/receipts".into(), body, busy, error, move |v| done.set(Some(v)));
        };
        if supplier.get_untracked() == "new" {
            save("/pharmacy/suppliers".into(), json!({"name": new_supplier.get_untracked()}), busy, error, move |v| {
                let id = v["id"].as_str().unwrap_or_default().to_string();
                get("/pharmacy/suppliers".into(), suppliers, error);
                supplier.set(id.clone());
                post(id);
            });
        } else {
            post(supplier.get_untracked());
        }
    };
    view! {
        <Sheet title="Receive goods" on_close=Callback::new(move |_| on_close.run(done.get_untracked().is_some()))>
            {move || match done.get() {
                Some(v) => view! {
                    <div class="sheet-body">
                        <div class="done-note">
                            <Icon name="check"/>
                            <div><b>{format!("Received {}", v["receipt_no"].as_str().unwrap_or(""))}</b>
                                <p class="muted">{format!("{} added to what we owe the supplier. The medicines are on the shelf.", rs(v["total"].as_i64().unwrap_or(0)))}</p></div>
                        </div>
                    </div>
                    <div class="sheet-foot"><button class="btn primary" on:click=move |_| on_close.run(true)>"Done"</button></div>
                }.into_any(),
                None => view! {
                    <div class="sheet-body wide">
                        <ErrorNote error=error/>
                        {move || order_no.get().map(|n| view! { <p class="muted">{format!("Against order {n}: what is still to come is filled in. Change the packs to what came.")}</p> })}
                        <div class="fields">
                            <div class="field"><label for="gr-sup">"Supplier"</label>
                                <select id="gr-sup" class="input" on:change=move |ev| supplier.set(event_target_value(&ev))>
                                    {move || suppliers.get().unwrap_or_default().into_iter().map(|s| {
                                        let id = s.id.clone();
                                        view! { <option value=s.id.clone() selected=move || supplier.get() == id>{s.name.clone()}</option> }
                                    }).collect_view()}
                                    <option value="new" selected=move || supplier.get() == "new">"New supplier…"</option>
                                </select></div>
                            <Show when=move || supplier.get() == "new">
                                <div class="field"><label for="gr-newsup">"New supplier's name"</label>
                                    <input id="gr-newsup" class="input" autocomplete="off" prop:value=move || new_supplier.get() on:input=move |ev| new_supplier.set(event_target_value(&ev))/></div>
                            </Show>
                            <div class="field"><label for="gr-bill">"Their bill no."</label>
                                <input id="gr-bill" class="input" autocomplete="off" prop:value=move || bill_no.get() on:input=move |ev| bill_no.set(event_target_value(&ev))/></div>
                            <div class="field"><label for="gr-date">"Bill date"</label>
                                <input id="gr-date" class="input" type="date" prop:value=move || bill_date.get() on:input=move |ev| bill_date.set(event_target_value(&ev))/></div>
                        </div>
                        <div class="table-wrap"><table class="grid gr-lines">
                            <thead><tr><th>"Medicine"</th><th>"Batch"</th><th>"Expiry"</th><th class="num">"Packs"</th><th class="num">"Free"</th><th class="num">"Cost / pack"</th><th class="num">"MRP / pack"</th><th class="num">"GST"</th><th></th></tr></thead>
                            <tbody>
                                <For each=move || lines.get() key=|l| l.key let:l>
                                    {
                                        let key = l.key;
                                        view! {
                                            <tr>
                                                <td><b>{l.medicine.name.clone()}</b><div class="sub">{format!("{} of {}", pack_word(&l.medicine.form), l.medicine.pack_size)}</div></td>
                                                <td>{cell(l.batch, "Batch", "text", "text")}</td>
                                                <td>{cell(l.expiry, "Expiry", "month", "text")}</td>
                                                <td class="num">{cell(l.packs, "Packs", "text", "numeric")}</td>
                                                <td class="num">{cell(l.free, "Free packs", "text", "numeric")}</td>
                                                <td class="num">{cell(l.cost, "Cost per pack", "text", "decimal")}</td>
                                                <td class="num">{cell(l.mrp, "MRP per pack", "text", "decimal")}</td>
                                                <td class="num">{format!("{}%", l.medicine.tax_rate)}</td>
                                                <td><button class="btn icon ghost" aria-label="Remove" on:click=move |_| lines.update(|v| v.retain(|x| x.key != key))><Icon name="close"/></button></td>
                                            </tr>
                                        }
                                    }
                                </For>
                            </tbody>
                        </table></div>
                        <div class="picker">
                            <input class="input" type="search" placeholder="Add a medicine from the bill" aria-label="Add a medicine" autocomplete="off"
                                prop:value=move || find.get() on:input=move |ev| search(event_target_value(&ev))/>
                            <Show when=move || !found.with(Vec::is_empty)>
                                <div class="list picks" role="listbox">
                                    {move || found.get().into_iter().map(|m| {
                                        let m2 = m.clone();
                                        view! { <button class="li" role="option" on:click=move |_| add(m2.clone())>
                                            <span class="grow">{m.name.clone()}</span><span class="muted small">{format!("{} on shelf", m.on_shelf)}</span></button> }
                                    }).collect_view()}
                                </div>
                            </Show>
                        </div>
                        <div class="stock-sum">
                            <span><b>{move || rs(subtotal())}</b>" before GST"</span>
                            <span><b>{move || rs(gst())}</b>" GST"</span>
                            <span><b>{move || rs(subtotal() + gst())}</b>" bill total (owed to supplier)"</span>
                        </div>
                    </div>
                    <div class="sheet-foot">
                        <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                        <button class="btn primary" disabled=move || busy.get() || lines.with(Vec::is_empty) on:click=receive>"Receive into Main shelf"</button>
                    </div>
                }.into_any(),
            }}
        </Sheet>
    }
}

#[component]
fn AddMedicine(on_close: Callback<Option<String>>, #[prop(optional)] change: Option<Row>) -> impl IntoView {
    let had = |f: fn(&Row) -> String, new: &str| RwSignal::new(change.as_ref().map(f).unwrap_or_else(|| new.to_owned()));
    let name = had(|m| m.name.clone(), "");
    let generic = had(|m| m.generic_name.clone().unwrap_or_default(), "");
    let form = had(|m| m.form.clone(), "tablet");
    let pack = had(|m| m.pack_size.to_string(), "10");
    let schedule = had(|m| m.schedule.clone(), "otc");
    let gst = had(|m| m.tax_rate.to_string(), "12");
    let mrp = had(|m| m.default_mrp.map(|p| rs(p * m.pack_size).replace(['₹', ','], "")).unwrap_or_default(), "");
    let hsn = had(|m| m.hsn_code.clone().unwrap_or_default(), "");
    let was = StoredValue::new(change.as_ref().map(|m| (m.id.clone(), m.form.clone(), m.unit.clone())));
    let is_new = change.is_none();
    let reorder = RwSignal::new(String::new());
    let barcode = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let go = move |_| {
        let pack_size: i64 = pack.get_untracked().trim().parse().unwrap_or(0);
        let unit = match form.get_untracked().as_str() {
            "tablet" => "tab",
            "capsule" => "cap",
            "syrup" | "suspension" | "drops" => "bottle",
            "sachet" => "sachet",
            "injection" => "vial",
            _ => "unit",
        };
        // What stock is already counted in stays, unless the form itself changes.
        let kept = was.get_value().filter(|w| w.1 == form.get_untracked()).map(|w| w.2);
        let unit = kept.unwrap_or_else(|| unit.to_owned());
        let body = json!({"name": name.get_untracked(), "generic_name": generic.get_untracked(), "hsn_code": hsn.get_untracked(), "form": form.get_untracked(), "pack_size": pack_size, "unit": unit,
            "schedule": schedule.get_untracked(), "tax_rate": gst.get_untracked().parse::<i64>().unwrap_or(12),
            "reorder_level": reorder.get_untracked().trim().parse::<i64>().unwrap_or(0), "reorder_quantity": pack_size * 10,
            "mrp_per_pack": parse_rupees(&mrp.get_untracked()), "barcodes": [barcode.get_untracked()]});
        let path = was.get_value().map(|w| format!("/pharmacy/catalog/{}", w.0)).unwrap_or_else(|| "/pharmacy/catalog".into());
        save(path, body, busy, error, move |v| on_close.run(v["id"].as_str().map(String::from)));
    };
    let sel = |id: &'static str, label: &'static str, sig: RwSignal<String>, opts: &'static [(&'static str, &'static str)]| {
        view! {
            <div class="field"><label for=id>{label}</label>
                <select id=id class="input" on:change=move |ev| sig.set(event_target_value(&ev))>
                    {opts.iter().map(|(v, t)| view! { <option value=*v selected=move || sig.get() == *v>{*t}</option> }).collect_view()}
                </select></div>
        }
    };
    view! {
        <Sheet title=if is_new { "New medicine" } else { "Change medicine" } on_close=Callback::new(move |_| on_close.run(None))>
            <div class="sheet-body">
                <ErrorNote error=error/>
                <div class="field"><label for="md-name">"Name and strength"</label>
                    <input id="md-name" class="input" placeholder="e.g. Paracetamol 650 mg" autocomplete="off" prop:value=move || name.get() on:input=move |ev| name.set(event_target_value(&ev))/></div>
                <div class="field"><label for="md-gen">"Generic name (optional)"</label>
                    <input id="md-gen" class="input" autocomplete="off" prop:value=move || generic.get() on:input=move |ev| generic.set(event_target_value(&ev))/></div>
                <div class="fields">
                    {sel("md-form", "Form", form, &[("tablet", "Tablet"), ("capsule", "Capsule"), ("syrup", "Syrup"), ("drops", "Drops"), ("injection", "Injection"), ("cream", "Cream"), ("sachet", "Sachet"), ("other", "Other")])}
                    <div class="field"><label for="md-pack">"Units in a pack"</label>
                        <input id="md-pack" class="input" inputmode="numeric" prop:value=move || pack.get() on:input=move |ev| pack.set(event_target_value(&ev))/></div>
                </div>
                <div class="fields">
                    {sel("md-sch", "Schedule", schedule, &[("otc", "OTC"), ("g", "G"), ("h", "H"), ("h1", "H1"), ("x", "X")])}
                    {sel("md-gst", "GST", gst, &[("0", "0%"), ("5", "5%"), ("12", "12%"), ("18", "18%"), ("28", "28%")])}
                </div>
                <div class="fields">
                    <div class="field"><label for="md-mrp">"MRP per pack"</label>
                        <input id="md-mrp" class="input" inputmode="decimal" placeholder="₹" prop:value=move || mrp.get() on:input=move |ev| mrp.set(event_target_value(&ev))/></div>
                    <div class="field"><label for="md-hsn">"HSN code (optional)"</label>
                        <input id="md-hsn" class="input" inputmode="numeric" autocomplete="off" prop:value=move || hsn.get() on:input=move |ev| hsn.set(event_target_value(&ev))/></div>
                </div>
                <div class="field" hidden=!is_new><label for="md-re">"Reorder at (units)"</label>
                    <input id="md-re" class="input" inputmode="numeric" prop:value=move || reorder.get() on:input=move |ev| reorder.set(event_target_value(&ev))/></div>
                {(!is_new).then(|| view! { <p class="muted small">"The MRP here is for stock without a price of its own. Batches already received keep theirs."</p> })}
                <div class="field" hidden=!is_new><label for="md-bar">"Barcode (optional)"</label>
                    <input id="md-bar" class="input" placeholder="Scan the pack" autocomplete="off" prop:value=move || barcode.get() on:input=move |ev| barcode.set(event_target_value(&ev))/></div>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(None)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=go>{if is_new { "Add medicine" } else { "Save" }}</button>
            </div>
        </Sheet>
    }
}

#[component]
fn Suppliers() -> impl IntoView {
    let list = RwSignal::new(None::<Vec<Supplier>>);
    let error = RwSignal::new(None::<String>);
    let open = RwSignal::new(None::<String>);
    let adding = RwSignal::new(false);
    let load = move || get("/pharmacy/suppliers".into(), list, error);
    load();
    view! {
        <ErrorNote error=error/>
        <div class="lab-split" style="--cols:minmax(200px,2fr) minmax(160px,1.2fr) minmax(140px,1fr) 130px" class:has-open=move || open.get().is_some()>
            <div class="panel lab-list">
                <div class="section spread"><b>"Suppliers"</b><button class="btn small" on:click=move |_| adding.set(true)><Icon name="plus"/>"Supplier"</button></div>
                {move || match list.get() {
                    None => view! { <p class="section muted">"Loading…"</p> }.into_any(),
                    Some(l) if l.is_empty() => view! { <Empty title="No suppliers yet" hint="Add one, or add a new supplier when you receive goods."/> }.into_any(),
                    Some(l) => view! {
                        <div class="thead" aria-hidden="true"><span>"Supplier"</span><span>"GSTIN"</span><span>"Phone"</span><span class="end">"You owe"</span></div>
                        <div class="list" role="list">
                            {l.into_iter().map(|s| {
                                let (id, id2) = (s.id.clone(), s.id.clone());
                                view! {
                                    <button class="li trow" role="listitem" class:sel=move || open.get().as_deref() == Some(id2.as_str()) on:click=move |_| open.set(Some(id.clone()))>
                                        <span class="who-cell grow"><span class="avatar" aria-hidden="true">{initials(&s.name)}</span>
                                            <span class="grow"><strong>{s.name.clone()}</strong>
                                                <div class="sub side">{s.phone.clone().or(s.gstin.clone())}</div></span></span>
                                        <span class="x mono">{s.gstin.clone()}</span>
                                        <span class="x">{s.phone.clone()}</span>
                                        <b class="end num">{rs(s.owed)}</b>
                                    </button>
                                }
                            }).collect_view()}
                        </div>
                    }.into_any(),
                }}
            </div>
            {move || open.get().map(|id| view! { <SupplierPanel id=id close=Callback::new(move |_| open.set(None)) reload=Callback::new(move |_| load())/> })}
        </div>
        <Show when=move || adding.get()>
            <AddSupplier on_close=Callback::new(move |made: Option<String>| { adding.set(false); if made.is_some() { load(); open.set(made); } })/>
        </Show>
    }
}

#[component]
fn AddSupplier(on_close: Callback<Option<String>>, #[prop(optional)] change: Option<Supplier>) -> impl IntoView {
    let is_new = change.is_none();
    let path = change.as_ref().map(|s| format!("/pharmacy/suppliers/{}", s.id)).unwrap_or_else(|| "/pharmacy/suppliers".into());
    let had = change.map(|s| [s.name, s.gstin.unwrap_or_default(), s.phone.unwrap_or_default(), s.address.unwrap_or_default()]).unwrap_or_default();
    let [name, gstin, phone, address] = had.map(RwSignal::new);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let input = |id: &'static str, label: &'static str, sig: RwSignal<String>| {
        view! {
            <div class="field"><label for=id>{label}</label>
                <input id=id class="input" autocomplete="off" prop:value=move || sig.get() on:input=move |ev| sig.set(event_target_value(&ev))/></div>
        }
    };
    view! {
        <Sheet title=if is_new { "New supplier" } else { "Change supplier" } on_close=Callback::new(move |_| on_close.run(None))>
            <div class="sheet-body">
                <ErrorNote error=error/>
                {input("sp-name", "Name", name)}
                {input("sp-gst", "GSTIN (optional)", gstin)}
                {input("sp-phone", "Phone (optional)", phone)}
                {input("sp-addr", "Address (optional)", address)}
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(None)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                    let body = json!({"name": name.get_untracked(), "gstin": gstin.get_untracked(), "phone": phone.get_untracked(), "address": address.get_untracked()});
                    save(path.clone(), body, busy, error, move |v| on_close.run(v["id"].as_str().map(String::from)));
                }>{if is_new { "Add supplier" } else { "Save" }}</button>
            </div>
        </Sheet>
    }
}

#[component]
fn SupplierPanel(id: String, close: Callback<()>, reload: Callback<()>) -> impl IntoView {
    let id = StoredValue::new(id);
    let data = RwSignal::new(None::<Account>);
    let error = RwSignal::new(None::<String>);
    let paying = RwSignal::new(false);
    let amount = RwSignal::new(String::new());
    let method = RwSignal::new("upi".to_string());
    let reference = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let changing = RwSignal::new(false);
    let load = move || get(format!("/pharmacy/suppliers/{}", id.get_value()), data, error);
    Effect::new(move |_| {
        id.get_value();
        load();
    });
    let pay = move |_| {
        let Some(paise) = parse_rupees(&amount.get_untracked()) else {
            error.set(Some("Give the amount paid".into()));
            return;
        };
        let body = json!({"amount": paise, "method": method.get_untracked(), "reference": reference.get_untracked()});
        save(format!("/pharmacy/suppliers/{}/pay", id.get_value()), body, busy, error, move |_| {
            paying.set(false);
            amount.set(String::new());
            reference.set(String::new());
            load();
            reload.run(());
        });
    };
    view! {
        <div class="panel lab-order">
            <button class="btn small ghost only-phone" on:click=move |_| close.run(())><Icon name="back"/>"All suppliers"</button>
            {move || changing.get().then(|| data.get_untracked()).flatten().map(|a| view! {
                <AddSupplier change=a.supplier on_close=Callback::new(move |done: Option<String>| { changing.set(false); if done.is_some() { load(); reload.run(()); } })/>
            })}
            <ErrorNote error=error/>
            {move || data.get().map(|a| view! {
                <div class="section">
                    <div class="spread">
                        <div><h2>{a.supplier.name.clone()}</h2>
                            <p class="muted">{owed_text(a.supplier.owed, a.ageing)}</p>
                            <button class="btn small" on:click=move |_| changing.set(true)>"Change"</button></div>
                        {(manager() && !paying.get()).then(|| view! { <button class="btn primary" on:click=move |_| paying.set(true)>"Pay supplier"</button> })}
                    </div>
                </div>
                <Show when=move || paying.get()>
                    <div class="section correct">
                        <div class="fields">
                            <div class="field"><label for="sp-amt">"Amount"</label>
                                <input id="sp-amt" class="input" inputmode="decimal" placeholder="₹" prop:value=move || amount.get() on:input=move |ev| amount.set(event_target_value(&ev))/></div>
                            <div class="field"><label for="sp-how">"Paid by"</label>
                                <select id="sp-how" class="input" on:change=move |ev| method.set(event_target_value(&ev))>
                                    <option value="upi" selected=true>"UPI"</option><option value="bank">"Bank transfer"</option><option value="cheque">"Cheque"</option><option value="cash">"Cash"</option>
                                </select></div>
                            <div class="field"><label for="sp-ref">"Reference"</label>
                                <input id="sp-ref" class="input" autocomplete="off" prop:value=move || reference.get() on:input=move |ev| reference.set(event_target_value(&ev))/></div>
                        </div>
                        <div class="row-end">
                            <button class="btn" on:click=move |_| paying.set(false)>"Cancel"</button>
                            <button class="btn primary" disabled=move || busy.get() on:click=pay>"Pay"</button>
                        </div>
                    </div>
                </Show>
                <div class="section">
                    {if a.entries.is_empty() {
                        view! { <p class="muted">"No bills yet."</p> }.into_any()
                    } else {
                        view! {
                            <div class="table-wrap"><table class="grid">
                                <thead><tr><th>"Date"</th><th>"What"</th><th class="num hide-sm">"Bill"</th><th class="num hide-sm">"Paid / returned"</th><th class="num">"Owed"</th></tr></thead>
                                <tbody>
                                    {a.entries.into_iter().map(|e| {
                                        let what = match e.kind.as_str() {
                                            "bill" => format!("Goods received, bill {}", e.reference_no.clone().unwrap_or_default()),
                                            "payment" => format!("Paid by {}{}", method_word(e.method.as_deref()), e.reference_no.clone().map(|r| format!(", ref {r}")).unwrap_or_default()),
                                            _ => format!("Goods returned{}{}", e.reference_no.clone().map(|r| format!(", credit note {r}")).unwrap_or_default(),
                                                e.notes.clone().map(|n| format!(", {n}")).unwrap_or_default()),
                                        };
                                        view! {
                                            <tr>
                                                <td>{crate::pages::bookings::day_text(&e.entry_date)}</td>
                                                <td>{what}<div class="sub only-sm">{match e.kind.as_str() { "bill" => format!("Bill {}", rs(e.amount)), "return" => format!("Returned {}", rs(-e.amount)), _ => format!("Paid {}", rs(-e.amount)) }}</div></td>
                                                <td class="num hide-sm">{(e.amount > 0).then(|| rs(e.amount))}</td>
                                                <td class="num hide-sm">{(e.amount < 0).then(|| rs(-e.amount))}</td>
                                                <td class="num">{rs(e.balance)}</td>
                                            </tr>
                                        }
                                    }).collect_view()}
                                </tbody>
                            </table></div>
                        }.into_any()
                    }}
                    <p class="muted small">"To send goods back, open the medicine on the shelf and choose Correct… › Return to supplier."</p>
                </div>
            })}
        </div>
    }
}

/// "Owed ₹193.74, 0–30 days ₹193.74": only the age buckets that hold money.
fn owed_text(owed: i64, ageing: [i64; 4]) -> String {
    let parts: Vec<String> =
        ["0–30 days", "31–60 days", "61–90 days", "over 90 days"].iter().zip(ageing).filter(|(_, v)| *v > 0).map(|(k, v)| format!("{k} {}", rs(v))).collect();
    if parts.is_empty() { format!("Owed {}", rs(owed)) } else { format!("Owed {}, {}", rs(owed), parts.join(", ")) }
}

fn method_word(m: Option<&str>) -> &'static str {
    match m {
        Some("cash") => "cash",
        Some("bank") => "bank transfer",
        Some("cheque") => "cheque",
        _ => "UPI",
    }
}

#[component]
fn Received() -> impl IntoView {
    let list = RwSignal::new(None::<Vec<Receipt>>);
    let error = RwSignal::new(None::<String>);
    get("/pharmacy/receipts".into(), list, error);
    view! {
        <ErrorNote error=error/>
        <div class="panel">
            {move || match list.get() {
                None => view! { <p class="section muted">"Loading…"</p> }.into_any(),
                Some(l) if l.is_empty() => view! { <Empty title="Nothing received yet" hint="Receive goods from a supplier's bill to bring medicines in."/> }.into_any(),
                Some(l) => view! {
                    <div class="table-wrap"><table class="grid">
                        <thead><tr><th>"No."</th><th>"Supplier"</th><th>"Their bill"</th><th class="num hide-sm">"Medicines"</th><th class="num">"Total"</th><th class="hide-sm">"Received"</th></tr></thead>
                        <tbody>
                            {l.into_iter().map(|r| view! {
                                <tr data-id=r.id.clone()>
                                    <td class="mono">{r.receipt_no.clone()}</td>
                                    <td>{r.supplier_name.clone()}</td>
                                    <td>{format!("{}, {}", r.bill_no, crate::pages::bookings::day_text(&r.bill_date))}</td>
                                    <td class="num hide-sm">{r.lines}</td>
                                    <td class="num">{rs(r.total)}</td>
                                    <td class="hide-sm">{format!("{}{}", ago(r.created_at), r.received_by.clone().map(|u| format!(", {u}")).unwrap_or_default())}</td>
                                </tr>
                            }).collect_view()}
                        </tbody>
                    </table></div>
                }.into_any(),
            }}
        </div>
    }
}
