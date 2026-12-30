//! Laboratory (mock-up docs/mockups/laboratory.html): the work queue by stage beside the open order —
//! collect the sample, enter results, verify, give the report, amend. New lab order for walk-ins and outside doctors.

use super::prints::{self, Label, Paper, Printing};
use super::settings::Sheet;
use crate::api::{self, Data, q};
use crate::app::Ctx;
use crate::model::Patient;
use crate::util::clock;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Icon, initials, rs};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Stage {
    key: String,
    label: String,
    count: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Card {
    id: String,
    order_no: String,
    status: String,
    priority: String,
    patient_name: String,
    mrn: String,
    #[serde(default)]
    gender: Option<String>,
    #[serde(default)]
    age: Option<i64>,
    #[serde(default)]
    doctor: Option<String>,
    #[serde(default)]
    tests: Option<String>,
    #[serde(default)]
    accession: Option<String>,
    created_at: i64,
}

#[derive(Deserialize)]
struct Worklist {
    data: Vec<Card>,
    stages: Vec<Stage>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Row {
    item_id: String,
    group: String,
    test_id: String,
    name: String,
    #[serde(default)]
    unit: Option<String>,
    result_type: String,
    options: Vec<String>,
    range: String,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    flag: Option<String>,
    flag_label: String,
    status: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Specimen {
    id: String,
    accession_no: String,
    specimen_type: String,
    #[serde(default)]
    container: Option<String>,
    status: String,
    collected_at: i64,
    #[serde(default)]
    rejection_reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Report {
    id: String,
    report_version: i64,
    status: String,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    amendment_reason: Option<String>,
    released_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Item {
    display: String,
    status: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Order {
    #[serde(flatten)]
    card: Card,
    source: String,
    #[serde(default)]
    clinical_notes: Option<String>,
    items: Vec<Item>,
    specimens: Vec<Specimen>,
    rows: Vec<Row>,
    reports: Vec<Report>,
    #[serde(default)]
    bill_total: Option<i64>,
    #[serde(default)]
    bill_balance: Option<i64>,
    #[serde(default)]
    bill_status: Option<String>,
    #[serde(default)]
    cancel_reason: Option<String>,
}

fn who(c: &Card) -> String {
    format!(
        "{}{}{}",
        c.patient_name,
        c.age.map(|a| format!(", {a} y")).unwrap_or_default(),
        c.gender.as_deref().and_then(|g| g.chars().next()).map(|g| format!(" {}", g.to_ascii_uppercase())).unwrap_or_default()
    )
}

fn flag_tone(flag: Option<&str>) -> &'static str {
    match flag {
        Some("LL" | "HH") => "crit",
        Some("L" | "H" | "A") => "high",
        _ => "",
    }
}

/// Lab managers (and admins) verify, give and amend reports and take cash; the server checks the permission too.
fn senior() -> bool {
    expect_context::<Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.is(&["lab_manager"])))
}

#[component]
pub fn Lab() -> impl IntoView {
    let lists = RwSignal::new(false);
    let back = Callback::new(move |_| set_timeout(move || lists.set(false), std::time::Duration::ZERO));
    let open = Callback::new(move |_| set_timeout(move || lists.set(true), std::time::Duration::ZERO));
    move || if lists.get() { view! { <super::lists::ListPage scans=false on_back=back/> }.into_any() } else { view! { <LabWork on_lists=open/> }.into_any() }
}

#[component]
fn LabWork(on_lists: Callback<()>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let stage = RwSignal::new("collect".to_string());
    let search = RwSignal::new(String::new());
    let stages = RwSignal::new(Vec::<Stage>::new());
    let cards = RwSignal::new(None::<Vec<Card>>);
    let error = RwSignal::new(None::<String>);
    let open = RwSignal::new(None::<String>);
    let adding = RwSignal::new(false);
    let load = move || {
        let url = format!("/lab/worklist?stage={}&search={}", stage.get_untracked(), q(&search.get_untracked()));
        spawn_local(async move {
            match api::get::<Worklist>(&url).await {
                Ok(w) => {
                    // A barcode that matches one order opens it.
                    if !search.get_untracked().trim().is_empty() && w.data.len() == 1 {
                        open.set(Some(w.data[0].id.clone()));
                    }
                    stages.set(w.stages);
                    cards.set(Some(w.data));
                }
                Err(e) => {
                    ctx.check(&e);
                    error.set(Some(e));
                }
            }
        })
    };
    Effect::new(move |_| {
        stage.track();
        load();
    });
    crate::live::refresh(&["lab_orders", "lab_order_items", "lab_results", "lab_reports", "lab_samples", "payments", "invoices"], 60, load);
    let reload = Callback::new(move |_| load());
    view! {
        <div class="page">
            <div class="tabs stages" role="radiogroup" aria-label="Stage">
                {move || stages.get().into_iter().map(|s| {
                    let key = s.key.clone();
                    let k2 = s.key.clone();
                    view! {
                        <button class="tab" role="radio" aria-checked=move || (stage.get() == key).to_string() class:on=move || stage.get() == k2
                            on:click=move |_| { search.set(String::new()); open.set(None); stage.set(s.key.clone()); }>
                            {s.label.clone()}<span class="count">{s.count}</span>
                        </button>
                    }
                }).collect_view()}
            </div>
            <div class="toolbar">
                <input class="input grow" type="search" placeholder="Scan a barcode, or search order no., MRN, name, phone" aria-label="Search lab orders"
                    prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))
                    on:keydown=move |ev| if ev.key() == "Enter" { load(); }/>
                {expect_context::<Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.is(&["lab_manager"]))).then(|| view! { <button class="btn" on:click=move |_| on_lists.run(())>"Tests and prices"</button> })}
                <button class="btn primary" on:click=move |_| adding.set(true)><Icon name="plus"/>"New lab order"</button>
            </div>
            <ErrorNote error=error/>
            <div class="lab-split" style="--cols:76px minmax(180px,1.6fr) minmax(140px,1fr) minmax(200px,2.4fr) 120px" class:has-open=move || open.get().is_some()>
                <div class="panel lab-list">
                    {move || match cards.get() {
                        None => view! { <p class="section muted">"Loading…"</p> }.into_any(),
                        Some(list) if list.is_empty() => view! { <Empty title="Nothing here" hint="Orders move here as their work moves on."/> }.into_any(),
                        Some(list) => view! {
                            <div class="thead" aria-hidden="true"><span>"In at"</span><span>"Patient"</span><span>"Order"</span><span>"Tests"</span><span></span></div>
                            <div class="list" role="list">
                                {list.into_iter().map(|c| {
                                    let id = c.id.clone();
                                    let id2 = c.id.clone();
                                    view! {
                                        <button class="li trow" role="listitem" class:sel=move || open.get().as_deref() == Some(id2.as_str()) on:click=move |_| open.set(Some(id.clone()))>
                                            <span class="x mono">{clock(c.created_at)}</span>
                                            <span class="who-cell grow"><span class="avatar" aria-hidden="true">{initials(&who(&c))}</span>
                                            <span class="grow">
                                                <strong>{who(&c)}</strong>
                                                <div class="sub side">{c.tests.clone().unwrap_or_default()}</div>
                                            </span></span>
                                            <span class="x mono">{c.accession.clone().unwrap_or_else(|| c.order_no.clone())}</span>
                                            <span class="x">{c.tests.clone().unwrap_or_default()}</span>
                                            <span class="pair"><span class="sub side">{clock(c.created_at)}</span>{(c.priority == "urgent").then(|| view! { <Badge tone="bad">"Urgent"</Badge> })}</span>
                                        </button>
                                    }
                                }).collect_view()}
                            </div>
                        }.into_any(),
                    }}
                </div>
                {move || open.get().map(|id| view! { <OrderPanel id=id close=Callback::new(move |_| open.set(None)) reload=reload/> })}
            </div>
            <Show when=move || adding.get()>
                <NewOrder on_close=Callback::new(move |made: Option<String>| {
                    adding.set(false);
                    if let Some(id) = made {
                        stage.set("collect".into());
                        open.set(Some(id));
                        load();
                    }
                })/>
            </Show>
        </div>
    }
}

const STEPS: [(&str, &[&str]); 4] =
    [("Sample", &["registered"]), ("Results", &["collected", "in_process"]), ("Verify", &["to_verify"]), ("Report", &["verified", "reported"])];

/// One label for each sample still good.
fn labels(o: &Order) -> Vec<Label> {
    let sex = o.card.gender.as_deref().and_then(|g| g.chars().next()).map(|g| g.to_ascii_uppercase().to_string());
    let about = [o.card.age.map(|a| format!("{a}y")), sex].into_iter().flatten().collect::<Vec<_>>().join(" ");
    o.specimens
        .iter()
        .filter(|s| s.status == "collected")
        .map(|s| Label {
            patient: o.card.patient_name.clone(),
            about: about.clone(),
            number: s.accession_no.clone(),
            tube: s.container.clone().unwrap_or_else(|| s.specimen_type.clone()),
            collected_at: s.collected_at,
        })
        .collect()
}

/// A private link for the patient, for a report already given.
#[component]
fn Share(order: String, close: Callback<()>) -> impl IntoView {
    let at = StoredValue::new(format!("/lab/orders/{order}/share"));
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    // Links that work now, and the one made here: (address, the day it ends).
    let working = RwSignal::new(0_i64);
    let made = RwSignal::new(None::<(String, String)>);
    let copied = RwSignal::new(false);
    spawn_local(async move {
        match api::get::<Data<Value>>(&at.get_value()).await {
            Ok(v) => working.set(v.data["working"].as_i64().unwrap_or(0)),
            Err(e) => error.set(Some(e)),
        }
    });
    let make = move |_| {
        super::settings::save(at.get_value(), json!({}), busy, error, move |v: Value| {
            let day = super::bills::day_of(v["expires_at"].as_i64().unwrap_or(0));
            made.set(Some((v["url"].as_str().unwrap_or_default().to_owned(), crate::util::day_text(&day))));
            working.update(|n| *n += 1);
        })
    };
    let stop = move |_| {
        busy.set(true);
        spawn_local(async move {
            match api::delete::<Value>(&at.get_value()).await {
                Ok(_) => {
                    made.set(None);
                    copied.set(false);
                    working.set(0);
                }
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        })
    };
    view! {
        <Sheet title="Share the report" on_close=close>
            <div class="sheet-body">
                <p>"Make a private link and send it to the patient. It opens without signing in, works for 7 days, and shows the newest report if it is amended."</p>
                <ErrorNote error=error/>
                {move || match made.get() {
                    None => view! { <button class="btn primary" disabled=move || busy.get() on:click=make>"Make a link"</button> }.into_any(),
                    Some((url, day)) => {
                        let (copy, wa) = (url.clone(), format!("https://wa.me/?text={}", q(&format!("Your lab report: {url}"))));
                        view! {
                            <div class="field">
                                <label for="share-url">"Link"</label>
                                <input id="share-url" class="input" readonly prop:value=url/>
                                <span class="hint">{format!("Works until {day}. Anyone who has it can read the report, so send it only to the patient.")}</span>
                            </div>
                            <div class="row-end">
                                <a class="btn" href=wa target="_blank" rel="noopener noreferrer">"Send on WhatsApp"</a>
                                <button class="btn primary" on:click=move |_| {
                                    let _ = window().navigator().clipboard().write_text(&copy);
                                    copied.set(true);
                                }>{move || if copied.get() { "Copied" } else { "Copy link" }}</button>
                            </div>
                        }.into_any()
                    }
                }}
                {move || (working.get() > 0).then(|| view! {
                    <div class="spread">
                        <span class="muted">{move || if working.get() == 1 { "1 link works now".to_owned() } else { format!("{} links work now", working.get()) }}</span>
                        <button class="btn small danger" disabled=move || busy.get() on:click=stop>"Stop sharing"</button>
                    </div>
                })}
            </div>
        </Sheet>
    }
}

#[component]
fn OrderPanel(id: String, close: Callback<()>, reload: Callback<()>) -> impl IntoView {
    let senior = senior();
    let id = StoredValue::new(id);
    let order = RwSignal::new(None::<Order>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let values = RwSignal::new(BTreeMap::<(String, String), String>::new());
    let conclusion = RwSignal::new(String::new());
    let amending = RwSignal::new(false);
    let reason = RwSignal::new(String::new());
    let rejecting = RwSignal::new(None::<String>);
    let cancelling = RwSignal::new(false);
    let reject_reason = RwSignal::new(String::new());
    let printing = RwSignal::new(None::<Paper>);
    let sharing = RwSignal::new(false);
    let set_order = move |o: Order| {
        values.set(o.rows.iter().map(|r| ((r.item_id.clone(), r.test_id.clone()), r.value.clone().unwrap_or_default())).collect());
        order.set(Some(o));
    };
    let load = move || {
        spawn_local(async move {
            match api::get::<Data<Order>>(&format!("/lab/orders/{}", id.get_value())).await {
                Ok(o) => set_order(o.data),
                Err(e) => error.set(Some(e)),
            }
        })
    };
    load();
    // Any step: post, then reload this order and the queue.
    // The step last tried, to try it again when someone lets the patient go ahead unpaid.
    let tried = StoredValue::new(None::<(String, Value)>);
    let stage = RwSignal::new("");
    let act = move |path: String, body: Value| {
        stage.set(if path.ends_with("/release") { "lab_report" } else { "lab_sample" });
        tried.set_value(Some((path.clone(), body.clone())));
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::post::<Value>(&path, body).await {
                Ok(_) => {
                    amending.set(false);
                    rejecting.set(None);
                    load();
                    reload.run(());
                }
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        })
    };
    let typed = move || -> Vec<Value> {
        let o = order.get_untracked();
        let v = values.get_untracked();
        o.map(|o| {
            o.rows
                .iter()
                .filter(|r| r.status != "verified" || amending.get_untracked())
                .filter_map(|r| {
                    let now = v.get(&(r.item_id.clone(), r.test_id.clone())).cloned().unwrap_or_default();
                    (now != r.value.clone().unwrap_or_default()).then(|| json!({"item_id": r.item_id, "test_id": r.test_id, "value": now}))
                })
                .collect()
        })
        .unwrap_or_default()
    };

    view! {
        <section class="panel lab-order" aria-label="Lab order">
            <ErrorNote error=error/>
            <super::pay_first::GoAhead shown=super::pay_first::refused(error) stage=stage.into() id=id.get_value()
                done=Callback::new(move |()| if let Some((path, body)) = tried.get_value() { act(path, body) })/>
            <Printing what=printing/>
            <Show when=move || sharing.get()><Share order=id.get_value() close=Callback::new(move |_| sharing.set(false))/></Show>
            {move || order.get().map(|o| {
                let status = o.card.status.clone();
                let editable = matches!(status.as_str(), "collected" | "in_process" | "to_verify");
                let step_now = STEPS.iter().position(|(_, s)| s.contains(&status.as_str())).unwrap_or(0);
                let reported = status == "reported";
                let bill = match (o.bill_status.as_deref(), o.bill_balance, o.bill_total) {
                    (Some("void"), ..) => "Bill made void".to_owned(),
                    (Some("draft"), _, Some(t)) => format!("On the visit bill, {}", rs(t)),
                    (_, Some(0), Some(t)) => format!("Paid {}", rs(t)),
                    (_, Some(b), Some(_)) => format!("{} due", rs(b)),
                    _ => String::new(),
                };
                let s1 = status.clone();
                view! {
                    <div class="section lab-head">
                        <button class="btn ghost small only-phone" on:click=move |_| close.run(())><Icon name="back"/>"Queue"</button>
                        <div class="spread">
                            <div>
                                <h2>{who(&o.card)}</h2>
                                <p class="muted small">{format!("{}, {}, {}{}", o.card.mrn, o.card.order_no,
                                    o.card.doctor.clone().map(|d| if o.source == "doctor" { format!("Dr. {}", d.trim_start_matches("Dr. ")) } else { format!("Sent by {d}") }).unwrap_or_else(|| "Self".into()),
                                    if bill.is_empty() { String::new() } else { format!(", {bill}") })}</p>
                                {o.clinical_notes.clone().map(|n| view! { <p class="small">{n}</p> })}
                            </div>
                            {(status != "cancelled").then(|| view! { <ol class="steps" aria-label="Progress">
                                {STEPS.iter().enumerate().map(|(i, (label, _))| {
                                    let cls = if reported || i < step_now { "st-done" } else if i == step_now { "st-now" } else { "" };
                                    view! { <li class=cls>{*label}</li> }
                                }).collect_view()}
                            </ol> })}
                        </div>
                    </div>
                    // Samples
                    {(!o.specimens.is_empty()).then(|| view! {
                        <div class="section">
                            <div class="spread">
                                <h3 class="label">"Samples"</h3>
                                {(!labels(&o).is_empty()).then(|| { let l = labels(&o); view! {
                                    <button class="btn small" on:click=move |_| prints::print(Paper::Labels(l.clone()), printing)>{if l.len() == 1 { "Print label" } else { "Print labels" }}</button>
                                } })}
                            </div>
                            <ul class="plain">
                                {o.specimens.iter().map(|s| {
                                    let sid = s.id.clone();
                                    let sid2 = s.id.clone();
                                    let can_reject = s.status == "collected" && editable;
                                    view! {
                                        <li class="spread">
                                            <span><strong class="mono">{s.accession_no.clone()}</strong>{format!(", {}, {}", s.container.clone().unwrap_or_else(|| s.specimen_type.clone()), clock(s.collected_at))}
                                                {s.rejection_reason.clone().map(|r| view! { <span class="hi">{format!(", Rejected: {r}")}</span> })}</span>
                                            {can_reject.then(|| view! { <button class="btn small ghost" on:click=move |_| rejecting.set(Some(sid.clone()))>"Reject"</button> })}
                                        </li>
                                        <Show when=move || rejecting.get().as_deref() == Some(sid2.as_str())>
                                            <li class="inline-form">
                                                <input class="input" placeholder="Why? e.g. Haemolysed" aria-label="Why is the sample rejected" prop:value=move || reject_reason.get() on:input=move |ev| reject_reason.set(event_target_value(&ev))/>
                                                <button class="btn small danger" disabled=move || reject_reason.get().trim().is_empty()
                                                    on:click=move |_| { let sid = rejecting.get_untracked().unwrap_or_default(); act(format!("/lab/specimens/{sid}/reject"), json!({"reason": reject_reason.get_untracked()})); }>"Reject sample"</button>
                                            </li>
                                        </Show>
                                    }
                                }).collect_view()}
                            </ul>
                        </div>
                    })}
                    {if s1 == "cancelled" {
                        let paid = matches!(o.bill_status.as_deref(), Some("paid" | "partially_paid"));
                        view! {
                            <div class="section">
                                <p class="note warn">{format!("Cancelled: {}", o.cancel_reason.clone().unwrap_or_default())}</p>
                                <p>{o.items.iter().map(|i| i.display.clone()).collect::<Vec<_>>().join(", ")}</p>
                                {match o.bill_status.as_deref() {
                                    _ if paid => Some("The patient has paid. Give the money back from Billing."),
                                    Some("issued") => Some("The bill still stands. Make it void in Billing if nothing else is on it."),
                                    _ => None,
                                }.map(|t| view! { <p class="muted small">{t}</p> })}
                            </div>
                        }.into_any()
                    } else if s1 == "registered" {
                        view! {
                            <div class="section">
                                <h3 class="label">"Tests"</h3>
                                <p>{o.items.iter().filter(|i| i.status == "pending").map(|i| i.display.clone()).collect::<Vec<_>>().join(", ")}</p>
                                <p class="muted small">"Collecting makes one numbered sample (the barcode) for each tube type."</p>
                            </div>
                            <Show when=move || cancelling.get()>
                                <div class="section inline-form">
                                    <input class="input" placeholder="Why? e.g. Patient declined" aria-label="Why are the tests cancelled" prop:value=move || reason.get() on:input=move |ev| reason.set(event_target_value(&ev))/>
                                    <button class="btn danger" disabled=move || busy.get() || reason.get().trim().is_empty()
                                        on:click=move |_| { act(format!("/lab/orders/{}/cancel", id.get_value()), json!({"reason": reason.get_untracked()})); cancelling.set(false); }>"Cancel tests"</button>
                                </div>
                            </Show>
                            <div class="section lab-foot"><button class="btn ghost" on:click=move |_| cancelling.update(|c| *c = !*c)>"Cancel…"</button>
                                <button class="btn primary" disabled=move || busy.get() on:click=move |_| act(format!("/lab/orders/{}/collect", id.get_value()), json!({}))>"Collect sample"</button>
                            </div>
                        }.into_any()
                    } else {
                        let rows = o.rows.clone();
                        let mut last_group = String::new();
                        view! {
                            <div class="section">
                                <table class="lab-res">
                                    <thead><tr><th>"Test"</th><th>"Result"</th><th>"Unit"</th><th>"Normal range"</th><th></th></tr></thead>
                                    <tbody>
                                        {rows.into_iter().map(|r| {
                                            let own = r.group == r.name;
                                            let head = if own {
                                                (!last_group.is_empty() && last_group != "-").then(|| "Other tests".to_string())
                                            } else {
                                                (r.group != last_group).then(|| r.group.clone())
                                            };
                                            let r_group = if own { "-".to_string() } else { r.group.clone() };
                                            last_group = r_group;
                                            let key = (r.item_id.clone(), r.test_id.clone());
                                            let k2 = key.clone();
                                            let can_type = (editable && r.status != "verified") || reported;
                                            let input = if r.result_type == "select" {
                                                let opts = r.options.clone();
                                                view! {
                                                    <select class="input" aria-label=r.name.clone() disabled=move || !(can_type && (!reported || amending.get()))
                                                        prop:value=move || values.with(|v| v.get(&key).cloned().unwrap_or_default())
                                                        on:change=move |ev| { let val = event_target_value(&ev); values.update(|v| { v.insert(k2.clone(), val); }); }>
                                                        <option value="">"—"</option>
                                                        {opts.into_iter().map(|o| view! { <option value=o.clone()>{o.clone()}</option> }).collect_view()}
                                                    </select>
                                                }.into_any()
                                            } else {
                                                view! {
                                                    <input class="input res-in" inputmode="decimal" autocomplete="off" aria-label=r.name.clone() disabled=move || !(can_type && (!reported || amending.get()))
                                                        prop:value=move || values.with(|v| v.get(&key).cloned().unwrap_or_default())
                                                        on:input=move |ev| { let val = event_target_value(&ev); values.update(|v| { v.insert(k2.clone(), val); }); }/>
                                                }.into_any()
                                            };
                                            let tone = flag_tone(r.flag.as_deref());
                                            view! {
                                                {head.map(|h| view! { <tr class="sect"><td colspan="5">{h}</td></tr> })}
                                                <tr>
                                                    <td>{r.name.clone()}</td>
                                                    <td>{input}</td>
                                                    <td class="muted">{r.unit.clone().unwrap_or_default()}</td>
                                                    <td class="muted">{r.range.clone()}</td>
                                                    <td>{(!r.flag_label.is_empty()).then(|| view! { <span class=format!("flag {tone}")>{r.flag_label.clone()}</span> })}</td>
                                                </tr>
                                            }
                                        }).collect_view()}
                                    </tbody>
                                </table>
                            </div>
                            {match s1.as_str() {
                                "collected" | "in_process" | "to_verify" => view! {
                                    <div class="section lab-foot">
                                        <span class="muted small">"Values out of range are marked when you save."</span>
                                        <div class="toolbar">
                                            <button class="btn" disabled=move || busy.get() on:click=move |_| act(format!("/lab/orders/{}/results", id.get_value()), json!({"values": typed()}))>"Save results"</button>
                                            {(s1 == "to_verify" && senior).then(|| view! {
                                                <button class="btn primary" disabled=move || busy.get() on:click=move |_| act(format!("/lab/orders/{}/verify", id.get_value()), json!({}))>"Verify"</button>
                                            })}
                                        </div>
                                    </div>
                                }.into_any(),
                                "verified" if !senior => view! {
                                    <div class="section"><p class="muted small">"Verified. A lab manager gives the report."</p></div>
                                }.into_any(),
                                "verified" => view! {
                                    <div class="section">
                                        <div class="field">
                                            <label for="lab-conc">"Comment on the report (optional)"</label>
                                            <textarea id="lab-conc" class="input" rows="2" prop:value=move || conclusion.get() on:input=move |ev| conclusion.set(event_target_value(&ev))></textarea>
                                        </div>
                                    </div>
                                    <div class="section lab-foot"><span class="muted small">"The report is frozen when given; the doctor is told."</span>
                                        <button class="btn primary" disabled=move || busy.get() on:click=move |_| act(format!("/lab/orders/{}/release", id.get_value()), json!({"conclusion": conclusion.get_untracked()}))>"Give report"</button>
                                    </div>
                                }.into_any(),
                                _ => view! {
                                    <div class="section">
                                        <ul class="plain small">
                                            {o.reports.iter().map(|r| view! {
                                                <li>
                                                    <strong>{format!("Version {}", r.report_version)}</strong>
                                                    {format!(", {}, {}", match r.status.as_str() { "superseded" => "replaced", "amended" => "amended", _ => "given" }, clock(r.released_at))}
                                                    {r.amendment_reason.clone().map(|a| format!(", {a}"))}
                                                    {r.conclusion.clone().map(|c| view! { <div class="muted">{c}</div> })}
                                                </li>
                                            }).collect_view()}
                                        </ul>
                                    </div>
                                    <Show when=move || amending.get()>
                                        <div class="section field">
                                            <label for="lab-why">"Why are you changing it?"</label>
                                            <input id="lab-why" class="input" prop:value=move || reason.get() on:input=move |ev| reason.set(event_target_value(&ev))/>
                                        </div>
                                    </Show>
                                    <div class="section lab-foot">
                                        {o.reports.first().map(|r| r.id.clone()).map(|rid| view! {
                                            <button class="btn" on:click=move |_| prints::print_report(format!("/lab/reports/{rid}"), Paper::Lab, printing, error)>"Print report"</button>
                                            <button class="btn" on:click=move |_| sharing.set(true)>"Share"</button>
                                        })}
                                        {move || if !senior {
                                            view! { <span></span> }.into_any()
                                        } else if amending.get() {
                                            view! { <button class="btn primary" disabled=move || busy.get() || reason.get().trim().is_empty()
                                                on:click=move |_| act(format!("/lab/orders/{}/amend", id.get_value()), json!({"values": typed(), "reason": reason.get_untracked()}))>"Give amended report"</button> }.into_any()
                                        } else {
                                            view! { <button class="btn" on:click=move |_| amending.set(true)>"Amend"</button> }.into_any()
                                        }}
                                    </div>
                                }.into_any(),
                            }}
                        }.into_any()
                    }}
                }
            })}
        </section>
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct CatalogTest {
    pub id: String,
    pub code: String,
    pub name: String,
    #[serde(default, alias = "modality")]
    pub category: Option<String>,
    #[serde(default)]
    pub price: Option<i64>,
}

/// Pick tests from the catalog: type to filter, tap to add. Used by the lab desk and the doctor.
#[component]
pub fn TestPicker(
    catalog: RwSignal<Vec<CatalogTest>>,
    chosen: RwSignal<Vec<CatalogTest>>,
    #[prop(into, default = "Add a test, e.g. CBC, HbA1c".to_string())] placeholder: String,
    #[prop(into, default = "Add a lab test".to_string())] label: String,
) -> impl IntoView {
    let text = RwSignal::new(String::new());
    let matches = move || {
        let t = text.get().trim().to_lowercase();
        if t.is_empty() {
            return vec![];
        }
        let have: Vec<String> = chosen.with(|c| c.iter().map(|x| x.id.clone()).collect());
        catalog.with(|c| {
            c.iter()
                .filter(|x| !have.contains(&x.id) && (x.name.to_lowercase().contains(&t) || x.code.to_lowercase().starts_with(&t)))
                .take(8)
                .cloned()
                .collect::<Vec<_>>()
        })
    };
    view! {
        <div class="tags">
            {move || chosen.get().into_iter().map(|t| {
                let id = t.id.clone();
                view! {
                    <span class="tag">{t.name.clone()}{t.price.map(|p| format!(", {}", rs(p)))}
                        <button class="tag-x" aria-label=format!("Remove {}", t.name) on:click=move |_| chosen.update(|c| c.retain(|x| x.id != id))>"×"</button>
                    </span>
                }
            }).collect_view()}
        </div>
        <input class="input" placeholder=placeholder aria-label=label autocomplete="off"
            prop:value=move || text.get() on:input=move |ev| text.set(event_target_value(&ev))/>
        <div class="list picks">
            {move || matches().into_iter().map(|t| {
                let t2 = t.clone();
                view! {
                    <button class="li" on:click=move |_| { chosen.update(|c| c.push(t2.clone())); text.set(String::new()); }>
                        <span class="grow">{t.name.clone()}<span class="muted small">{t.category.clone().map(|c| format!(", {}", modality_label(&c))).unwrap_or_default()}</span></span>
                        <span class="muted">{t.price.map(rs).unwrap_or_default()}</span>
                    </button>
                }
            }).collect_view()}
        </div>
    }
}

/// How staff call a scan type; lab sections pass through.
pub fn modality_label(m: &str) -> String {
    match m {
        "xray" => "X-ray".into(),
        "ultrasound" => "Ultrasound".into(),
        "ct" => "CT".into(),
        "mri" => "MRI".into(),
        "mammography" => "Mammography".into(),
        other => other.into(),
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(crate) struct Referrer {
    pub id: String,
    pub name: String,
}

/// Walk-in or outside referral: patient, tests, who sent them, urgent; register (bill due) or register and take cash.
#[component]
fn NewOrder(on_close: Callback<Option<String>>) -> impl IntoView {
    let senior = senior();
    let search = RwSignal::new(String::new());
    let found = RwSignal::new(Vec::<Patient>::new());
    let picked = RwSignal::new(None::<Patient>);
    let new_name = RwSignal::new(String::new());
    let new_phone = RwSignal::new(String::new());
    let new_age = RwSignal::new(String::new());
    let catalog = RwSignal::new(Vec::<CatalogTest>::new());
    let chosen = RwSignal::new(Vec::<CatalogTest>::new());
    let referrers = RwSignal::new(Vec::<Referrer>::new());
    let sent_by = RwSignal::new(String::new());
    let urgent = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    spawn_local(async move {
        if let Ok(c) = api::get::<Data<Vec<CatalogTest>>>("/lab/catalog").await {
            catalog.set(c.data);
        }
        if let Ok(r) = api::get::<Data<Vec<Referrer>>>("/lab/referring-doctors").await {
            referrers.set(r.data);
        }
    });
    Effect::new(move |_| {
        let s = search.get();
        if s.trim().len() < 2 {
            found.set(vec![]);
            return;
        }
        spawn_local(async move {
            if let Ok(r) = api::get::<Data<Vec<Patient>>>(&format!("/patients?q={}", q(&s))).await
                && search.get_untracked() == s
            {
                found.set(r.data);
            }
        });
    });
    let total = move || chosen.with(|c| c.iter().filter_map(|t| t.price).sum::<i64>());
    let save = move |pay: bool| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let patient = match picked.get_untracked() {
                Some(p) => Ok(p),
                None => {
                    let age = new_age.get_untracked().trim().parse::<i64>().ok();
                    let phone = Some(new_phone.get_untracked()).filter(|p| !p.trim().is_empty());
                    api::post::<Data<Patient>>("/patients", json!({"name": new_name.get_untracked(), "phone": phone, "age": age})).await.map(|d| d.data)
                }
            };
            let sent = sent_by.get_untracked();
            let known = referrers.get_untracked().into_iter().find(|r| r.name.eq_ignore_ascii_case(sent.trim()));
            let res = match patient {
                Ok(p) => {
                    let body = json!({
                        "patient_id": p.id, "tests": chosen.get_untracked().iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
                        "referring_doctor_id": known.as_ref().map(|k| k.id.clone()),
                        "referring_doctor_name": if known.is_none() && !sent.trim().is_empty() { Some(sent.trim().to_string()) } else { None },
                        "urgent": urgent.get_untracked(),
                        "payment": if pay { Some(json!({"method": "cash"})) } else { None },
                    });
                    api::post::<Data<Value>>("/lab/orders", body).await.map(|d| d.data["order_id"].as_str().map(String::from))
                }
                Err(e) => Err(e),
            };
            busy.set(false);
            match res {
                Ok(id) => on_close.run(id),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    view! {
        <Sheet title="New lab order" on_close=Callback::new(move |_| on_close.run(None))>
            <div class="sheet-body">
                <ErrorNote error=error/>
                {move || match picked.get() {
                    Some(p) => view! {
                        <div>
                            <span class="label">"Patient"</span>
                            <div class="chosen">
                                <div class="grow"><strong>{p.name.clone()}</strong><div class="muted small">{format!("{} {}", p.mrn, p.phone.clone().unwrap_or_default())}</div></div>
                                <button class="btn small" on:click=move |_| picked.set(None)>"Change"</button>
                            </div>
                        </div>
                    }.into_any(),
                    None => view! {
                        <div>
                            <div class="field">
                                <label for="lab-psearch">"Find the patient"</label>
                                <input id="lab-psearch" class="input" autocomplete="off" placeholder="Name, phone or MRN" prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))/>
                            </div>
                            <div class="results list">
                                {move || found.get().into_iter().map(|p| {
                                    let p2 = p.clone();
                                    view! {
                                        <button class="li" on:click=move |_| picked.set(Some(p2.clone()))>
                                            <strong class="grow clip">{p.name.clone()}</strong>
                                            <span class="sub">{format!("{} {}", p.mrn, p.phone.clone().unwrap_or_default())}</span>
                                        </button>
                                    }
                                }).collect_view()}
                            </div>
                            <div class="divider">"or a new patient"</div>
                            <div class="fields">
                                <div class="field"><label for="lab-nname">"Name"</label>
                                    <input id="lab-nname" class="input" autocomplete="off" prop:value=move || new_name.get() on:input=move |ev| new_name.set(event_target_value(&ev))/></div>
                                <div class="field"><label for="lab-nphone">"Phone"</label>
                                    <input id="lab-nphone" class="input" inputmode="tel" autocomplete="off" prop:value=move || new_phone.get() on:input=move |ev| new_phone.set(event_target_value(&ev))/></div>
                                <div class="field"><label for="lab-nage">"Age"</label>
                                    <input id="lab-nage" class="input" inputmode="numeric" autocomplete="off" prop:value=move || new_age.get() on:input=move |ev| new_age.set(event_target_value(&ev))/></div>
                            </div>
                        </div>
                    }.into_any(),
                }}
                <fieldset class="field">
                    <legend class="label">"Tests"</legend>
                    <TestPicker catalog=catalog chosen=chosen/>
                </fieldset>
                <div class="field">
                    <label for="lab-sent">"Sent by (outside doctor)"</label>
                    <input id="lab-sent" class="input" list="lab-referrers" autocomplete="off" placeholder="Leave empty for self" prop:value=move || sent_by.get() on:input=move |ev| sent_by.set(event_target_value(&ev))/>
                    <datalist id="lab-referrers">{move || referrers.get().into_iter().map(|r| view! { <option value=r.name.clone()></option> }).collect_view()}</datalist>
                </div>
                <label class="check"><input type="checkbox" prop:checked=move || urgent.get() on:change=move |ev| urgent.set(event_target_checked(&ev))/>"Urgent"</label>
                <p class="total">{move || format!("Total {}", rs(total()))}</p>
            </div>
            <div class="sheet-foot">
                <button class="btn" disabled=move || busy.get() || chosen.with(Vec::is_empty) on:click=move |_| save(false)>"Register"</button>
                {senior.then(|| view! {
                    <button class="btn primary" disabled=move || busy.get() || chosen.with(Vec::is_empty) on:click=move |_| save(true)>"Register & take cash"</button>
                })}
            </div>
        </Sheet>
    }
}

/// The test or scan with this name: the same words, or the only one that has them all.
pub fn by_name(list: &[CatalogTest], name: &str) -> Option<CatalogTest> {
    let plain = |s: &str| s.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect::<String>();
    let want = plain(name);
    if let Some(t) = list.iter().find(|t| plain(&t.name).split_whitespace().eq(want.split_whitespace())) {
        return Some(t.clone());
    }
    let mut near = list.iter().filter(|t| {
        let has = plain(&t.name);
        want.split_whitespace().all(|w| has.split_whitespace().any(|h| h == w))
    });
    let first = near.next()?;
    near.next().is_none().then(|| first.clone())
}
