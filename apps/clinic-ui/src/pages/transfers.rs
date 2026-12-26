//! Stock → Transfers (mock-up docs/mockups/stock-transfers.html, port step 7f): ask another clinic for stock or send
//! it some; the sending clinic approves and sends, the other says what came. Quantities are units (a tablet).

use super::settings::{Sheet, save};
use super::stock::{get, month, pack_word};
use crate::api::{self, Data, q};
use crate::util::ago;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Icon};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Map, Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Place {
    id: String,
    name: String,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
struct Can {
    approve: bool,
    send: bool,
    receive: bool,
    cancel: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Transfer {
    id: String,
    transfer_no: String,
    from_name: String,
    to_name: String,
    status: String,
    notes: Option<String>,
    requested_by_name: Option<String>,
    approved_by_name: Option<String>,
    sent_by_name: Option<String>,
    received_by_name: Option<String>,
    short_reason: Option<String>,
    cancel_reason: Option<String>,
    created_at: i64,
    medicines: i64,
    short: i64,
    can: Can,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(crate) struct List {
    own: Option<String>,
    clinics: Vec<Place>,
    pub(crate) to_do: i64,
    rows: Vec<Transfer>,
}

impl List {
    /// Transfers make sense only with two clinics or more.
    pub(crate) fn useful(&self) -> bool {
        self.clinics.len() > 1
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Item {
    id: String,
    name: String,
    form: String,
    pack_size: i64,
    quantity: i64,
    on_shelf: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Batch {
    id: String,
    name: String,
    batch_no: String,
    expiry_date: String,
    sent: i64,
    received: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Detail {
    #[serde(flatten)]
    transfer: Transfer,
    items: Vec<Item>,
    batches: Vec<Batch>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Found {
    id: String,
    name: String,
    form: String,
    pack_size: i64,
    from_has: i64,
    to_has: i64,
}

fn badge(t: &Transfer) -> impl IntoView + use<> {
    let (tone, text) = match t.status.as_str() {
        "requested" => ("warn", "Waiting for approval".to_string()),
        "approved" => ("warn", "Approved, to send".into()),
        "sent" => ("info", "On the way".into()),
        "received" if t.short > 0 => ("warn", format!("{} short", t.short)),
        "received" => ("ok", "Received".into()),
        _ => ("", "Cancelled".into()),
    };
    view! { <Badge tone=tone>{text}</Badge> }
}

/// "3 strips" for 30 tablets of ten; nothing when it is not whole packs.
pub(crate) fn packs(form: &str, pack_size: i64, n: i64) -> String {
    if pack_size < 2 || n < 1 || n % pack_size != 0 {
        return String::new();
    }
    let (k, w) = (n / pack_size, pack_word(form));
    format!(
        "{k} {w}{}",
        if k == 1 {
            ""
        } else if w.ends_with('x') {
            "es"
        } else {
            "s"
        }
    )
}

fn number(s: &str) -> i64 {
    if s.trim().is_empty() { 0 } else { s.trim().parse().unwrap_or(-1) }
}

#[component]
pub fn Transfers(list: RwSignal<Option<List>>, reload: Callback<()>) -> impl IntoView {
    let open = RwSignal::new(None::<String>);
    // Some(true) = asking for stock, Some(false) = sending some.
    let writing = RwSignal::new(None::<bool>);
    view! {
        <div class="spread order-head">
            <p class="muted">"Move stock between your clinics."</p>
            <div class="row">
                <button class="btn" on:click=move |_| writing.set(Some(false))>"Send stock"</button>
                <button class="btn primary" on:click=move |_| writing.set(Some(true))>"Ask for stock"</button>
            </div>
        </div>
        <div class="lab-split" style="--cols:minmax(130px,1fr) minmax(150px,1.5fr) minmax(150px,1.5fr) 100px minmax(110px,1fr) 170px" class:has-open=move || open.get().is_some()>
            <div class="panel lab-list">
                {move || match list.get() {
                    None => view! { <p class="section muted">"Loading…"</p> }.into_any(),
                    Some(l) if l.rows.is_empty() => view! { <Empty title="No transfers yet" hint="Ask another clinic for a medicine you are short of, or send them some."/> }.into_any(),
                    Some(l) => view! {
                        <div class="thead" aria-hidden="true"><span>"Transfer"</span><span>"From"</span><span>"To"</span><span class="end">"Medicines"</span><span>"When"</span><span>"Status"</span></div>
                        <div class="list" role="list">
                            {l.rows.into_iter().map(|t| {
                                let (id, id2) = (t.id.clone(), t.id.clone());
                                view! {
                                    <button class="li trow" role="listitem" class:sel=move || open.get().as_deref() == Some(id2.as_str()) on:click=move |_| open.set(Some(id.clone()))>
                                        <span class="grow">
                                            <strong class="mono">{t.transfer_no.clone()}</strong>
                                            <div class="sub side">{format!("{} to {}", t.from_name, t.to_name)}</div>
                                            <div class="sub side">{ago(t.created_at)}</div>
                                        </span>
                                        <span class="x">{t.from_name.clone()}</span>
                                        <span class="x">{t.to_name.clone()}</span>
                                        <span class="x end num">{t.medicines}</span>
                                        <span class="x">{ago(t.created_at)}</span>
                                        {badge(&t)}
                                    </button>
                                }
                            }).collect_view()}
                        </div>
                    }.into_any(),
                }}
            </div>
            {move || open.get().map(|id| view! { <Panel id=id close=Callback::new(move |_| open.set(None)) reload=reload/> })}
        </div>
        {move || writing.get().and_then(|ask| list.get_untracked().map(|l| view! {
            <Editor ask=ask own=l.own clinics=l.clinics on_close=Callback::new(move |made: Option<String>| {
                writing.set(None);
                if made.is_some() { reload.run(()); open.set(made); }
            })/>
        }))}
    }
}

#[component]
fn Panel(id: String, close: Callback<()>, reload: Callback<()>) -> impl IntoView {
    let detail = RwSignal::new(None::<Detail>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let cancelling = RwSignal::new(false);
    let reason = RwSignal::new(String::new());
    // What was typed, by row id, when it differs from all.
    let typed = RwSignal::new(std::collections::BTreeMap::<String, String>::new());
    let id = StoredValue::new(id);
    let load = move || get(format!("/pharmacy/transfers/{}", id.get_value()), detail, error);
    load();
    let act = move |what: &'static str, body: Value| {
        save(format!("/pharmacy/transfers/{}/{what}", id.get_value()), body, busy, error, move |_| {
            cancelling.set(false);
            reason.set(String::new());
            typed.set(Default::default());
            load();
            reload.run(());
        });
    };
    let numbers = move || typed.get_untracked().iter().map(|(k, v)| (k.clone(), json!(number(v)))).collect::<Map<String, Value>>();
    let box_ = move |row: String, all: i64, label: String| {
        let (a, b) = (row.clone(), row);
        view! {
            <input class="input" inputmode="numeric" autocomplete="off" aria-label=label
                prop:value=move || typed.with(|t| t.get(&a).cloned().unwrap_or_else(|| all.to_string()))
                on:input=move |ev| typed.update(|t| { t.insert(b.clone(), event_target_value(&ev)); })/>
        }
    };
    view! {
        <div class="panel bill-panel">
            <ErrorNote error=error/>
            {move || detail.get().map(|d| {
                let t = d.transfer.clone();
                let can = t.can;
                let batches = StoredValue::new(d.batches.clone());
                let short = move || batches.with_value(|b| b.iter().map(|b| (b.sent - typed.with(|t| t.get(&b.id).map(|v| number(v)).unwrap_or(b.sent))).max(0)).sum::<i64>());
                let people = [("Asked by", &t.requested_by_name), ("approved by", &t.approved_by_name), ("sent by", &t.sent_by_name), ("received by", &t.received_by_name)]
                    .into_iter()
                    .filter_map(|(w, n)| n.as_ref().map(|n| format!("{w} {n}")))
                    .collect::<Vec<_>>()
                    .join(", ");
                view! {
                    <div class="section spread">
                        <div><h2>{format!("{} → {}", t.from_name, t.to_name)}</h2><p class="muted">{t.transfer_no.clone()}</p></div>
                        <div class="row">{badge(&t)}<button class="btn icon ghost" aria-label="Close" on:click=move |_| close.run(())><Icon name="close"/></button></div>
                    </div>
                    {if d.batches.is_empty() {
                        view! {
                            <div class="table-wrap"><table class="grid gr-lines">
                                <thead><tr><th>"Medicine"</th><th class="num">{if can.send { "On your shelf".to_string() } else { format!("{} has", t.from_name) }}</th><th class="num">"Asked"</th>
                                    {can.send.then(|| view! { <th class="num">"Send"</th> })}</tr></thead>
                                <tbody>{d.items.iter().map(|i| {
                                    let give = i.quantity.min(i.on_shelf);
                                    // Offer what the shelf can give.
                                    if can.send && give < i.quantity && !typed.with_untracked(|t| t.contains_key(&i.id)) {
                                        let id = i.id.clone();
                                        typed.update_untracked(|t| { t.insert(id, give.to_string()); });
                                    }
                                    view! {
                                        <tr><td><b>{i.name.clone()}</b><div class="sub">{packs(&i.form, i.pack_size, i.quantity)}</div></td>
                                            <td class="num">{i.on_shelf}</td><td class="num">{i.quantity}</td>
                                            {can.send.then(|| view! { <td class="num">{box_(i.id.clone(), i.quantity, format!("Send {}", i.name))}</td> })}</tr>
                                    }
                                }).collect_view()}</tbody>
                            </table></div>
                            {can.send.then(|| view! { <p class="section muted">"The batches that expire first go first."</p> })}
                        }.into_any()
                    } else {
                        view! {
                            <div class="table-wrap"><table class="grid gr-lines">
                                <thead><tr><th>"Medicine"</th><th class="num">"Sent"</th>{(can.receive || t.status == "received").then(|| view! { <th class="num">"Came"</th> })}</tr></thead>
                                <tbody>{d.batches.iter().map(|b| view! {
                                    <tr><td><b>{b.name.clone()}</b><div class="sub">{format!("{}, {}", b.batch_no, month(&b.expiry_date))}</div></td>
                                        <td class="num">{b.sent}</td>
                                        {can.receive.then(|| view! { <td class="num">{box_(b.id.clone(), b.sent, format!("{} {} came", b.name, b.batch_no))}</td> })}
                                        {b.received.map(|r| view! { <td class="num">{r}</td> })}</tr>
                                }).collect_view()}</tbody>
                            </table></div>
                        }.into_any()
                    }}
                    {t.notes.clone().map(|n| view! { <p class="section">{n}</p> })}
                    <p class="section muted">{people}</p>
                    {t.short_reason.clone().map(|r| view! { <p class="section note-bad">{format!("{} did not come: {r}", t.short)}</p> })}
                    {t.cancel_reason.clone().map(|r| view! { <p class="section note-bad">{format!("Cancelled: {r}")}</p> })}
                    {(t.status == "requested" && !can.approve).then(|| view! { <p class="section muted">{format!("Waiting for {} to approve.", t.from_name)}</p> })}
                    <Show when=move || can.receive && short() != 0>
                        <div class="section field">
                            <label for="trf-short">{move || format!("{} missing. What happened?", short())}</label>
                            <input id="trf-short" class="input" autocomplete="off" prop:value=move || reason.get() on:input=move |ev| reason.set(event_target_value(&ev))/>
                        </div>
                    </Show>
                    <Show when=move || cancelling.get()>
                        <div class="section reject-row">
                            <input class="input grow" placeholder="Why cancel" aria-label="Why cancel" prop:value=move || reason.get() on:input=move |ev| reason.set(event_target_value(&ev))/>
                            <button class="btn danger" disabled=move || busy.get() on:click=move |_| act("cancel", json!({"reason": reason.get_untracked()}))>"Cancel transfer"</button>
                        </div>
                    </Show>
                    {(can.cancel || can.approve || can.send || can.receive).then(|| view! {
                        <div class="section actions">
                            {can.cancel.then(|| view! { <button class="btn danger" on:click=move |_| cancelling.update(|c| *c = !*c)>"Cancel…"</button> })}
                            {can.approve.then(|| view! { <button class="btn primary" disabled=move || busy.get() on:click=move |_| act("approve", json!({}))>"Approve"</button> })}
                            {can.send.then(|| view! { <button class="btn primary" disabled=move || busy.get() on:click=move |_| act("send", json!({"sending": numbers()}))>"Send"</button> })}
                            {can.receive.then(|| view! { <button class="btn primary" disabled=move || busy.get() on:click=move |_| act("receive", json!({"received": numbers(), "short_reason": reason.get_untracked()}))>"Put on our shelf"</button> })}
                        </div>
                    })}
                }
            })}
        </div>
    }
}

#[derive(Clone, Debug)]
struct EditLine {
    medicine: Found,
    qty: RwSignal<String>,
}

#[component]
fn Editor(ask: bool, own: Option<String>, clinics: Vec<Place>, on_close: Callback<Option<String>>) -> impl IntoView {
    // The user's own clinic is one side; the other is picked. Someone who works for every clinic picks both.
    let mine = own.clone().unwrap_or_else(|| clinics.first().map(|c| c.id.clone()).unwrap_or_default());
    let other = clinics.iter().find(|c| c.id != mine).map(|c| c.id.clone()).unwrap_or_default();
    let (from, to) = if ask { (other, mine) } else { (mine, other) };
    let (from, to) = (RwSignal::new(from), RwSignal::new(to));
    let clinics = StoredValue::new(clinics);
    let own = StoredValue::new(own);
    let lines = RwSignal::new(Vec::<EditLine>::new());
    let find = RwSignal::new(String::new());
    let found = RwSignal::new(Vec::<Found>::new());
    let notes = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let owner = StoredValue::new(Owner::current().expect("the sheet has an owner"));
    let url = move |text: &str| format!("/pharmacy/transfers/medicines?from={}&to={}&q={}", from.get_untracked(), to.get_untracked(), q(text));
    let search = move |text: String| {
        find.set(text.clone());
        if text.trim().len() < 2 {
            found.set(vec![]);
            return;
        }
        let url = url(&text);
        spawn_local(async move {
            if let Ok(d) = api::get::<Data<Vec<Found>>>(&url).await
                && find.get_untracked() == text
            {
                found.set(d.data);
            }
        });
    };
    // Another clinic picked: what the two clinics have changes for the lines already written.
    let again = move || {
        found.set(vec![]);
        find.set(String::new());
        for l in lines.get_untracked() {
            let url = url(&l.medicine.name);
            spawn_local(async move {
                if let Ok(d) = api::get::<Data<Vec<Found>>>(&url).await {
                    lines.update(|v| {
                        for x in v.iter_mut() {
                            if let Some(f) = d.data.iter().find(|f| f.id == x.medicine.id) {
                                x.medicine = f.clone();
                            }
                        }
                    });
                }
            });
        }
    };
    let pick = move |label: &'static str, id: &'static str, side: RwSignal<String>, fixed: bool| {
        view! {
            <div class="field"><label for=id>{label}</label>
                <select id=id class="input" disabled=fixed on:change=move |ev| { side.set(event_target_value(&ev)); again(); }>
                    {clinics.get_value().into_iter().map(|c| {
                        let me = c.id.clone();
                        view! { <option value=c.id.clone() selected=move || side.get() == me>{c.name.clone()}</option> }
                    }).collect_view()}
                </select></div>
        }
    };
    let fixed = own.with_value(Option::is_some);
    let heads = match (fixed, ask) {
        (false, _) => ("Sender has", "Receiver has"),
        (true, true) => ("They have", "You have"),
        (true, false) => ("You have", "They have"),
    };
    let send = move || {
        let body = json!({
            "from_clinic_id": from.get_untracked(), "to_clinic_id": to.get_untracked(), "notes": notes.get_untracked(),
            "lines": lines.get_untracked().iter().map(|l| json!({"medicine_id": l.medicine.id, "quantity": number(&l.qty.get_untracked())})).collect::<Vec<_>>(),
        });
        save("/pharmacy/transfers".into(), body, busy, error, move |v| on_close.run(v["id"].as_str().map(String::from)));
    };
    view! {
        <Sheet title=if ask { "Ask for stock" } else { "Send stock" } on_close=Callback::new(move |_| on_close.run(None))>
            <div class="sheet-body wide">
                <ErrorNote error=error/>
                <div class="form2">{pick("From", "trf-from", from, fixed && !ask)}{pick("To", "trf-to", to, fixed && ask)}</div>
                <Show when=move || !lines.with(Vec::is_empty)>
                    <div class="table-wrap"><table class="grid gr-lines">
                        <thead><tr><th>"Medicine"</th><th class="num">{heads.0}</th><th class="num">{heads.1}</th><th class="num">"How many"</th><th></th></tr></thead>
                        <tbody>{move || lines.get().into_iter().map(|l| {
                            let (qty, m) = (l.qty, l.medicine);
                            let (id, form, size) = (m.id.clone(), m.form.clone(), m.pack_size);
                            view! {
                                <tr>
                                    <td><b>{m.name.clone()}</b><div class="sub">{format!("{} of {}", pack_word(&m.form), m.pack_size)}</div></td>
                                    <td class="num">{m.from_has}</td><td class="num">{m.to_has}</td>
                                    <td class="num"><input class="input" inputmode="numeric" autocomplete="off" aria-label=format!("How many {}", m.name) prop:value=move || qty.get() on:input=move |ev| qty.set(event_target_value(&ev))/>
                                        <div class="sub">{move || packs(&form, size, number(&qty.get()))}</div></td>
                                    <td><button class="btn icon ghost" aria-label="Remove" on:click=move |_| lines.update(|v| v.retain(|x| x.medicine.id != id))><Icon name="close"/></button></td>
                                </tr>
                            }
                        }).collect_view()}</tbody>
                    </table></div>
                </Show>
                <div class="picker">
                    <input class="input" type="search" placeholder="Add a medicine" aria-label="Add a medicine" autocomplete="off"
                        prop:value=move || find.get() on:input=move |ev| search(event_target_value(&ev))/>
                    <Show when=move || !found.with(Vec::is_empty)>
                        <div class="list picks" role="listbox">
                            {move || found.get().into_iter().map(|m| {
                                let m2 = m.clone();
                                view! { <button class="li" role="option" on:click=move |_| {
                                    let m = m2.clone();
                                    if !lines.with_untracked(|l| l.iter().any(|x| x.medicine.id == m.id)) {
                                        let qty = owner.with_value(|o| o.clone()).with(|| RwSignal::new(String::new()));
                                        lines.update(|l| l.push(EditLine { medicine: m, qty }));
                                    }
                                    find.set(String::new());
                                    found.set(vec![]);
                                }><span class="grow">{m.name.clone()}</span><span class="muted small">{format!("{} {}, {} {}", heads.0, m.from_has, heads.1.to_lowercase(), m.to_has)}</span></button> }
                            }).collect_view()}
                        </div>
                    </Show>
                </div>
                <div class="field"><label for="trf-notes">"Note (optional)"</label>
                    <input id="trf-notes" class="input" autocomplete="off" prop:value=move || notes.get() on:input=move |ev| notes.set(event_target_value(&ev))/></div>
            </div>
            <div class="sheet-foot">
                <button class="btn primary" disabled=move || busy.get() || lines.with(Vec::is_empty) on:click=move |_| send()>{if ask { "Ask" } else { "Next" }}</button>
            </div>
        </Sheet>
    }
}
