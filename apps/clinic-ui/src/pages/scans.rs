//! Radiology (mock-up docs/mockups/radiology.html): the work queue by stage beside the open scan —
//! book a room and time, start, finish, write and sign the report, amend. New scan for walk-ins and outside doctors.

use super::lab::{CatalogTest, Referrer, TestPicker, modality_label};
use super::prints::{self, Paper, Printing, Slip};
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

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Stage {
    key: String,
    label: String,
    count: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Card {
    id: String,
    accession_no: String,
    status: String,
    scan: String,
    modality: String,
    #[serde(default)]
    starts_at: Option<i64>,
    #[serde(default)]
    room: Option<String>,
    order_no: String,
    priority: String,
    patient_name: String,
    mrn: String,
    #[serde(default)]
    gender: Option<String>,
    #[serde(default)]
    age: Option<i64>,
    #[serde(default)]
    doctor: Option<String>,
    source: String,
    created_at: i64,
}

#[derive(Deserialize)]
struct Worklist {
    data: Vec<Card>,
    stages: Vec<Stage>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Report {
    id: String,
    report_version: i64,
    status: String,
    #[serde(default)]
    findings: Option<String>,
    #[serde(default)]
    impression: Option<String>,
    #[serde(default)]
    advice: Option<String>,
    urgent: i64,
    #[serde(default)]
    signed_at: Option<i64>,
    #[serde(default)]
    amendment_reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Exam {
    #[serde(flatten)]
    card: Card,
    #[serde(default)]
    room_id: Option<String>,
    duration_minutes: i64,
    #[serde(default)]
    preparation: Option<String>,
    #[serde(default)]
    clinical_notes: Option<String>,
    #[serde(default)]
    started_at: Option<i64>,
    #[serde(default)]
    done_at: Option<i64>,
    #[serde(default)]
    notes: Option<String>,
    reports: Vec<Report>,
    #[serde(default)]
    bill_total: Option<i64>,
    #[serde(default)]
    bill_balance: Option<i64>,
    #[serde(default)]
    bill_status: Option<String>,
    #[serde(default)]
    images: Vec<Image>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Image {
    id: String,
    title: String,
    mime: String,
    size: i64,
}

/// Open an image of a scan in a new tab, through a private link; the opening is noted in the record.
pub(super) fn open_image(id: String, error: RwSignal<Option<String>>) {
    spawn_local(async move {
        match api::post::<Data<Value>>(&format!("/radiology/images/{id}/link"), json!({})).await {
            Ok(d) => api::open(d.data["url"].as_str().unwrap_or_default()),
            Err(e) => error.set(Some(e)),
        }
    });
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Room {
    id: String,
    name: String,
    modalities: String,
}

/// One room's day.
#[derive(Clone, Debug, Deserialize, PartialEq)]
struct RoomDay {
    name: String,
    scans: Vec<BookedScan>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct BookedScan {
    #[serde(flatten)]
    card: Card,
    ends_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Slot {
    starts_at: i64,
    label: String,
    free: bool,
    #[serde(default)]
    closed: Option<String>,
}

fn signed_or_off(status: &str) -> bool {
    matches!(status, "reported" | "cancelled")
}

/// The slip the patient takes along.
fn slip(e: &Exam) -> Slip {
    Slip {
        clinic: expect_context::<Ctx>().session.with_untracked(|s| s.as_ref().map(|s| s.clinic.name.clone())).unwrap_or_default(),
        scan: e.card.scan.clone(),
        when: e.card.starts_at.map(when),
        room: e.card.room.clone(),
        patient: who(&e.card),
        numbers: format!("{}, {}", e.card.mrn, e.card.order_no),
        number: e.card.accession_no.clone(),
        preparation: e.preparation.clone(),
    }
}

fn who(c: &Card) -> String {
    format!(
        "{}{}{}",
        c.patient_name,
        c.age.map(|a| format!(", {a} y")).unwrap_or_default(),
        c.gender.as_deref().and_then(|g| g.chars().next()).map(|g| format!(" {}", g.to_ascii_uppercase())).unwrap_or_default()
    )
}

/// "Wed 23 Dec, 11:00" for a booked time.
fn when(ms: i64) -> String {
    format!("{}, {}", crate::pages::bookings::day_text(&day_of(ms)), clock(ms))
}

/// `YYYY-MM-DD` (India time) of a moment.
fn day_of(ms: i64) -> String {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64((ms + 19_800_000) as f64));
    format!("{:04}-{:02}-{:02}", d.get_utc_full_year(), d.get_utc_month() + 1, d.get_utc_date())
}

fn role(roles: &[&str]) -> bool {
    expect_context::<Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.is(roles)))
}

#[component]
pub fn Scans() -> impl IntoView {
    let lists = RwSignal::new(false);
    let back = Callback::new(move |_| set_timeout(move || lists.set(false), std::time::Duration::ZERO));
    let open = Callback::new(move |_| set_timeout(move || lists.set(true), std::time::Duration::ZERO));
    move || if lists.get() { view! { <super::lists::ListPage scans=true on_back=back/> }.into_any() } else { view! { <ScansWork on_lists=open/> }.into_any() }
}

#[component]
fn ScansWork(on_lists: Callback<()>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let stage = RwSignal::new("book".to_string());
    let search = RwSignal::new(String::new());
    let stages = RwSignal::new(Vec::<Stage>::new());
    let cards = RwSignal::new(None::<Vec<Card>>);
    let error = RwSignal::new(None::<String>);
    let open = RwSignal::new(None::<String>);
    let adding = RwSignal::new(false);
    let desk = role(&["radiology_technician", "radiologist"]);
    // The day by room, beside the stages.
    let by_room = RwSignal::new(false);
    let day = RwSignal::new(crate::util::today_iso());
    let rooms = RwSignal::new(None::<Vec<RoomDay>>);
    let load_day = move || {
        let d = day.get_untracked();
        spawn_local(async move {
            let r = api::get::<Data<Vec<RoomDay>>>(&format!("/radiology/day?date={}", q(&d))).await;
            // Another day was picked meanwhile.
            if day.try_get_untracked().as_ref() != Some(&d) {
                return;
            }
            match r {
                Ok(r) => rooms.set(Some(r.data)),
                Err(e) => {
                    ctx.check(&e);
                    error.set(Some(e));
                }
            }
        })
    };
    let load = move || {
        if by_room.get_untracked() {
            load_day();
        }
        let url = format!("/radiology/worklist?stage={}&search={}", stage.get_untracked(), q(&search.get_untracked()));
        spawn_local(async move {
            match api::get::<Worklist>(&url).await {
                Ok(w) => {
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
    Effect::new(move |_| {
        day.track();
        if by_room.get() {
            rooms.set(None);
            load_day();
        }
    });
    crate::live::refresh(&["scan_orders", "scan_exams", "scan_reports", "payments", "invoices"], 60, load);
    let reload = Callback::new(move |_| load());
    view! {
        <div class="page">
            <div class="tabs stages" role="radiogroup" aria-label="Stage">
                {move || stages.get().into_iter().map(|s| {
                    let key = s.key.clone();
                    let k2 = s.key.clone();
                    view! {
                        <button class="tab" role="radio" aria-checked=move || (!by_room.get() && stage.get() == key).to_string() class:on=move || !by_room.get() && stage.get() == k2
                            on:click=move |_| { search.set(String::new()); open.set(None); by_room.set(false); stage.set(s.key.clone()); }>
                            {s.label.clone()}<span class="count">{s.count}</span>
                        </button>
                    }
                }).collect_view()}
                <button class="tab" role="radio" aria-checked=move || by_room.get().to_string() class:on=move || by_room.get()
                    on:click=move |_| { search.set(String::new()); open.set(None); by_room.set(true); }>"By room"</button>
            </div>
            <div class="toolbar">
                {move || by_room.get().then(|| view! {
                    <input class="input" style="width:auto" type="date" aria-label="Day" prop:value=move || day.get()
                        on:change=move |ev| { let d = event_target_value(&ev); if !d.is_empty() { open.set(None); day.set(d); } }/>
                })}
                <input class="input grow" type="search" placeholder="Scan a slip barcode, or search scan no., MRN, name, phone" aria-label="Search scans"
                    prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))
                    on:keydown=move |ev| if ev.key() == "Enter" { by_room.set(false); load(); }/>
                {role(&["radiologist"]).then(|| view! { <button class="btn" on:click=move |_| on_lists.run(())>"Scans and rooms"</button> })}
                {desk.then(|| view! { <button class="btn primary" on:click=move |_| adding.set(true)><Icon name="plus"/>"New scan"</button> })}
            </div>
            <ErrorNote error=error/>
            <div class="lab-split" style="--cols:76px minmax(180px,1.6fr) minmax(140px,1fr) minmax(180px,2fr) minmax(110px,1fr) 120px" class:has-open=move || open.get().is_some()>
                {move || if by_room.get() { view! { <div class="room-day lab-list">{move || match rooms.get() {
                    None => view! { <p class="section muted">"Loading…"</p> }.into_any(),
                    Some(r) if r.is_empty() => view! { <div class="panel"><Empty title="No scan rooms" hint="A radiologist adds them in Scans and rooms."/></div> }.into_any(),
                    Some(r) => r.into_iter().map(|r| view! { <RoomPanel r=r open=open/> }).collect_view().into_any(),
                }}</div> }.into_any() } else { view! { <div class="panel lab-list">
                    {move || match cards.get() {
                        None => view! { <p class="section muted">"Loading…"</p> }.into_any(),
                        Some(list) if list.is_empty() => view! { <Empty title="Nothing here" hint="Scans move here as their work moves on."/> }.into_any(),
                        Some(list) => view! {
                            <div class="thead" aria-hidden="true"><span>"Time"</span><span>"Patient"</span><span>"Scan no."</span><span>"Scan"</span><span>"Room"</span><span></span></div>
                            <div class="list" role="list">
                                {list.into_iter().map(|c| {
                                    let id = c.id.clone();
                                    let id2 = c.id.clone();
                                    let side = match (c.starts_at, c.status.as_str()) {
                                        (Some(t), "booked") => clock(t),
                                        _ => clock(c.created_at),
                                    };
                                    view! {
                                        <button class="li trow" role="listitem" class:sel=move || open.get().as_deref() == Some(id2.as_str()) on:click=move |_| open.set(Some(id.clone()))>
                                            <span class="x mono">{side.clone()}</span>
                                            <span class="who-cell grow"><span class="avatar" aria-hidden="true">{initials(&who(&c))}</span>
                                            <span class="grow">
                                                <strong>{who(&c)}</strong>
                                                <div class="sub side">{c.scan.clone()}</div>
                                            </span></span>
                                            <span class="x mono">{c.accession_no.clone()}</span>
                                            <span class="x">{c.scan.clone()}</span>
                                            <span class="x">{c.room.clone()}</span>
                                            <span class="pair"><span class="sub side">{side}</span>{(c.priority == "urgent").then(|| view! { <Badge tone="bad">"Urgent"</Badge> })}</span>
                                        </button>
                                    }
                                }).collect_view()}
                            </div>
                        }.into_any(),
                    }}
                </div> }.into_any() }}
                {move || open.get().map(|id| view! { <ExamPanel id=id close=Callback::new(move |_| open.set(None)) reload=reload/> })}
            </div>
            <Show when=move || adding.get()>
                <NewScan on_close=Callback::new(move |made: Option<String>| {
                    adding.set(false);
                    if let Some(id) = made {
                        by_room.set(false);
                        stage.set("book".into());
                        open.set(Some(id));
                        load();
                    }
                })/>
            </Show>
        </div>
    }
}

/// A room and its scans by time; a tap opens the scan.
#[component]
fn RoomPanel(r: RoomDay, open: RwSignal<Option<String>>) -> impl IntoView {
    view! {
        <section class="panel">
            <div class="section spread"><h2 class="section-title grow">{r.name}</h2>
                <span class="muted small">{match r.scans.len() { 0 => "Free all day".to_owned(), 1 => "1 scan".to_owned(), n => format!("{n} scans") }}</span></div>
            <div class="list">
                {r.scans.into_iter().map(|s| {
                    let (id, id2) = (s.card.id.clone(), s.card.id.clone());
                    let (tone, state) = match s.card.status.as_str() {
                        "in_progress" => ("info", "Scanning"),
                        "done" => ("warn", "To report"),
                        "reported" => ("ok", "Signed"),
                        _ if s.card.priority == "urgent" => ("bad", "Urgent"),
                        _ => ("plain", ""),
                    };
                    view! {
                        <button class="li" class:sel=move || open.get().as_deref() == Some(id2.as_str()) on:click=move |_| open.set(Some(id.clone()))>
                            <span class="grow"><strong>{who(&s.card)}</strong>
                                <div class="sub">{format!("{} to {}", clock(s.card.starts_at.unwrap_or_default()), clock(s.ends_at))}</div>
                                <div class="sub">{s.card.scan.clone()}</div></span>
                            {(!state.is_empty()).then(|| view! { <Badge tone=tone>{state}</Badge> })}
                        </button>
                    }
                }).collect_view()}
            </div>
        </section>
    }
}

const STEPS: [(&str, &[&str]); 4] = [("Book", &["to_book", "booked"]), ("Scan", &["in_progress"]), ("Report", &["done"]), ("Signed", &["reported"])];

#[component]
fn ExamPanel(id: String, close: Callback<()>, reload: Callback<()>) -> impl IntoView {
    let id = StoredValue::new(id);
    let desk = role(&["radiology_technician", "radiologist"]);
    let reporter = role(&["radiologist"]);
    let exam = RwSignal::new(None::<Exam>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let rooms = RwSignal::new(Vec::<Room>::new());
    let room = RwSignal::new(String::new());
    let day = RwSignal::new(day_of(js_sys::Date::now() as i64));
    let slots = RwSignal::new(Vec::<Slot>::new());
    let pick = RwSignal::new(None::<i64>);
    let notes = RwSignal::new(String::new());
    let findings = RwSignal::new(String::new());
    let impression = RwSignal::new(String::new());
    let advice = RwSignal::new(String::new());
    let urgent = RwSignal::new(false);
    let amending = RwSignal::new(false);
    let reason = RwSignal::new(String::new());
    let cancelling = RwSignal::new(false);
    let saved = RwSignal::new(None::<String>);
    let set_exam = move |e: Exam| {
        if let Some(r) = e.reports.first() {
            findings.set(r.findings.clone().unwrap_or_default());
            impression.set(r.impression.clone().unwrap_or_default());
            advice.set(r.advice.clone().unwrap_or_default());
            urgent.set(r.urgent == 1);
        }
        if let Some(r) = e.room_id.clone() {
            room.set(r);
        }
        if let Some(t) = e.card.starts_at {
            day.set(day_of(t));
        }
        exam.set(Some(e));
    };
    let load = move || {
        spawn_local(async move {
            match api::get::<Data<Exam>>(&format!("/radiology/exams/{}", id.get_value())).await {
                Ok(e) => set_exam(e.data),
                Err(e) => error.set(Some(e)),
            }
        })
    };
    load();
    if desk {
        spawn_local(async move {
            if let Ok(r) = api::get::<Data<Vec<Room>>>("/radiology/rooms").await {
                rooms.set(r.data);
            }
        });
    }
    // The first room for this kind of scan, once both are known.
    Effect::new(move |_| {
        let (Some(e), list) = (exam.get(), rooms.get()) else { return };
        if room.get_untracked().is_empty()
            && let Some(r) = list.iter().find(|r| r.modalities.split(',').any(|m| m == e.card.modality)).or(list.first())
        {
            room.set(r.id.clone());
        }
    });
    // Free times for the room and day.
    Effect::new(move |_| {
        let (r, d) = (room.get(), day.get());
        let Some(e) = exam.get() else { return };
        if r.is_empty() || !desk || !matches!(e.card.status.as_str(), "to_book" | "booked") {
            return;
        }
        let url = format!("/radiology/slots?room_id={}&date={}&minutes={}&except={}", q(&r), q(&d), e.duration_minutes, q(&e.card.id));
        spawn_local(async move {
            if let Ok(s) = api::get::<Data<Vec<Slot>>>(&url).await {
                slots.set(s.data);
            }
        });
    });
    let printing = RwSignal::new(None::<Paper>);
    // The step last tried, to try it again when someone lets the patient go ahead unpaid.
    let tried = StoredValue::new(None::<(String, Value)>);
    let stage = RwSignal::new("");
    let act = move |path: String, body: Value| {
        stage.set(if path.ends_with("/sign") { "scan_report" } else { "scan_start" });
        tried.set_value(Some((path.clone(), body.clone())));
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::post::<Value>(&path, body).await {
                Ok(_) => {
                    amending.set(false);
                    cancelling.set(false);
                    pick.set(None);
                    load();
                    reload.run(());
                }
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        })
    };
    let report_body = move || json!({"findings": findings.get_untracked(), "impression": impression.get_untracked(), "advice": advice.get_untracked(), "urgent": urgent.get_untracked()});
    let save_draft = move |_| {
        let body = report_body();
        spawn_local(async move {
            match api::post::<Value>(&format!("/radiology/exams/{}/report", id.get_value()), body).await {
                Ok(_) => saved.set(Some(clock(js_sys::Date::now() as i64))),
                Err(e) => error.set(Some(e)),
            }
        })
    };

    view! {
        <section class="panel lab-order" aria-label="Scan">
            <ErrorNote error=error/>
            <super::pay_first::GoAhead shown=super::pay_first::refused(error) stage=stage.into() id=id.get_value()
                done=Callback::new(move |()| if let Some((path, body)) = tried.get_value() { act(path, body) })/>
            <Printing what=printing/>
            {move || exam.get().map(|e| {
                let report_id = e.reports.first().map(|r| r.id.clone());
                let paper = (desk && !signed_or_off(&e.card.status)).then(|| slip(&e));
                let status = e.card.status.clone();
                let step_now = STEPS.iter().position(|(_, s)| s.contains(&status.as_str())).unwrap_or(0);
                let signed = status == "reported";
                let bill = match (e.bill_status.as_deref(), e.bill_balance, e.bill_total) {
                    (Some("draft"), _, Some(t)) => format!("On the visit bill, {}", rs(t)),
                    (_, Some(0), Some(t)) => format!("Paid {}", rs(t)),
                    (_, Some(b), Some(_)) => format!("{} due", rs(b)),
                    _ => String::new(),
                };
                let sent = e.card.doctor.clone().map(|d| if e.card.source == "doctor" { format!("Dr. {}", d.trim_start_matches("Dr. ")) } else { format!("Sent by {d}") }).unwrap_or_else(|| "Self".into());
                let s1 = status.clone();
                view! {
                    <div class="section lab-head">
                        <button class="btn ghost small only-phone" on:click=move |_| close.run(())><Icon name="back"/>"Queue"</button>
                        <div class="spread">
                            <div>
                                <h2>{who(&e.card)}</h2>
                                <p class="muted small">{format!("{}, {}, {}{}", e.card.mrn, e.card.order_no, sent, if bill.is_empty() { String::new() } else { format!(", {bill}") })}</p>
                                {e.clinical_notes.clone().map(|n| view! { <p class="small">{n}</p> })}
                            </div>
                            <ol class="steps" aria-label="Progress">
                                {STEPS.iter().enumerate().map(|(i, (label, _))| {
                                    let cls = if signed || i < step_now { "st-done" } else if i == step_now { "st-now" } else { "" };
                                    view! { <li class=cls>{*label}</li> }
                                }).collect_view()}
                            </ol>
                        </div>
                    </div>
                    <div class="section">
                        <h3>{format!("{}, {} min", e.card.scan, e.duration_minutes)}<span class="muted small">{format!(", {}", modality_label(&e.card.modality))}</span></h3>
                        <div class="spread"><p class="mono small">{e.card.accession_no.clone()}</p>
                            {paper.map(|p| view! { <button class="btn small" on:click=move |_| prints::print(Paper::Slip(p.clone()), printing)>"Print slip"</button> })}
                        </div>
                        {e.card.starts_at.map(|t| view! { <p class="small">{format!("Booked {}, {}", when(t), e.card.room.clone().unwrap_or_default())}</p> })}
                        {e.preparation.clone().map(|p| view! { <p class="muted small">{format!("Preparation: {p}")}</p> })}
                        {e.started_at.map(|t| view! { <p class="small">{format!("Started {}{}", clock(t), e.done_at.map(|d| format!(", done {}", clock(d))).unwrap_or_default())}</p> })}
                        {e.notes.clone().map(|n| view! { <p class="small">{format!("Scan notes: {n}")}</p> })}
                    </div>
                    {(!e.images.is_empty() || (desk && matches!(s1.as_str(), "in_progress" | "done"))).then(|| view! {
                        <Images exam=id.get_value() images=e.images.clone() can_change=desk && matches!(s1.as_str(), "in_progress" | "done") on_change=Callback::new(move |()| load())/>
                    })}
                    {match s1.as_str() {
                        "to_book" | "booked" if desk => view! {
                            <div class="section">
                                <div class="fields">
                                    <div class="field">
                                        <label for="rad-room">"Room"</label>
                                        <select id="rad-room" class="input" prop:value=move || room.get() on:change=move |ev| { pick.set(None); room.set(event_target_value(&ev)); }>
                                            {move || rooms.get().into_iter().map(|r| view! { <option value=r.id.clone()>{r.name.clone()}</option> }).collect_view()}
                                        </select>
                                    </div>
                                    <div class="field">
                                        <label for="rad-day">"Day"</label>
                                        <input id="rad-day" class="input" type="date" prop:value=move || day.get() on:change=move |ev| { pick.set(None); day.set(event_target_value(&ev)); }/>
                                    </div>
                                </div>
                                <span class="label">"Free times"</span>
                                {move || slots.with(|l| l.iter().find_map(|s| s.closed.clone())).map(|why| view! { <p class="note warn">{format!("Clinic closed: {why}")}</p> })}
                                <div class="chips slots" role="radiogroup" aria-label="Free times">
                                    {move || {
                                        let list = slots.get();
                                        if list.iter().all(|s| !s.free) {
                                            return view! { <p class="muted small">"No free time on this day."</p> }.into_any();
                                        }
                                        list.into_iter().filter(|s| s.free).map(|s| {
                                            let at = s.starts_at;
                                            view! { <button class="chip" role="radio" aria-checked=move || (pick.get() == Some(at)).to_string() class:on=move || pick.get() == Some(at) on:click=move |_| pick.set(Some(at))>{s.label.clone()}</button> }
                                        }).collect_view().into_any()
                                    }}
                                </div>
                            </div>
                            <Show when=move || cancelling.get()>
                                <div class="section inline-form">
                                    <input class="input" placeholder="Why? e.g. Patient declined" aria-label="Why is the scan cancelled" prop:value=move || reason.get() on:input=move |ev| reason.set(event_target_value(&ev))/>
                                    <button class="btn danger" disabled=move || busy.get() || reason.get().trim().is_empty()
                                        on:click=move |_| act(format!("/radiology/exams/{}/cancel", id.get_value()), json!({"reason": reason.get_untracked()}))>"Cancel scan"</button>
                                </div>
                            </Show>
                            <div class="section lab-foot">
                                <button class="btn" disabled=move || busy.get() on:click=move |_| act(format!("/radiology/exams/{}/start", id.get_value()), json!({}))>
                                    {if s1 == "booked" { "Start scan" } else { "Start now" }}
                                </button>
                                <div class="toolbar">
                                    <button class="btn ghost" on:click=move |_| cancelling.update(|c| *c = !*c)>"Cancel…"</button>
                                    <button class="btn primary" disabled=move || busy.get() || pick.get().is_none()
                                        on:click=move |_| act(format!("/radiology/exams/{}/book", id.get_value()), json!({"room_id": room.get_untracked(), "starts_at": pick.get_untracked()}))>
                                        {if s1 == "booked" { "Move booking" } else { "Book" }}
                                    </button>
                                </div>
                            </div>
                        }.into_any(),
                        "in_progress" if desk => view! {
                            <div class="section field">
                                <label for="rad-notes">"Scan notes (optional)"</label>
                                <input id="rad-notes" class="input" placeholder="e.g. Contrast 80 mL" prop:value=move || notes.get() on:input=move |ev| notes.set(event_target_value(&ev))/>
                            </div>
                            <div class="section lab-foot"><span class="muted small">"The report opens for the radiologist when the scan is done."</span>
                                <button class="btn primary" disabled=move || busy.get() on:click=move |_| act(format!("/radiology/exams/{}/done", id.get_value()), json!({"notes": notes.get_untracked()}))>"Scan done"</button>
                            </div>
                        }.into_any(),
                        "done" if reporter => view! {
                            <ReportForm findings=findings impression=impression advice=advice urgent=urgent/>
                            <div class="section lab-foot">
                                <span class="muted small">{move || saved.get().map(|t| format!("Saved {t}. ")).unwrap_or_default()}"Signing freezes this version and tells the doctor."</span>
                                <div class="toolbar">
                                    <button class="btn" on:click=save_draft>"Save draft"</button>
                                    <button class="btn primary" disabled=move || busy.get() || impression.get().trim().is_empty()
                                        on:click=move |_| act(format!("/radiology/exams/{}/sign", id.get_value()), report_body())>"Sign report"</button>
                                </div>
                            </div>
                        }.into_any(),
                        "done" => view! { <div class="section"><p class="muted small">"Waiting for the radiologist's report."</p></div> }.into_any(),
                        "reported" => {
                            let reports = e.reports.clone();
                            view! {
                                <Show when=move || amending.get() fallback=move || {
                                    let reports = reports.clone();
                                    view! {
                                        <div class="section">
                                            {reports.first().cloned().map(|r| view! {
                                                <div class="scan-report">
                                                    {r.findings.clone().map(|f| view! { <p class="pre">{f}</p> })}
                                                    <p><strong>"Impression: "</strong>{r.impression.clone().unwrap_or_default()}</p>
                                                    {r.advice.clone().map(|a| view! { <p><strong>"Advice: "</strong>{a}</p> })}
                                                </div>
                                            })}
                                            <ul class="plain small">
                                                {reports.iter().map(|r| view! {
                                                    <li>
                                                        <strong>{format!("Version {}", r.report_version)}</strong>
                                                        {format!(", {}{}", match r.status.as_str() { "superseded" => "replaced", "amended" => "amended", _ => "signed" }, r.signed_at.map(|t| format!(", {}", clock(t))).unwrap_or_default())}
                                                        {r.amendment_reason.clone().map(|a| format!(", {a}"))}
                                                        {(r.urgent == 1).then_some(", urgent")}
                                                    </li>
                                                }).collect_view()}
                                            </ul>
                                        </div>
                                    }
                                }>
                                    <ReportForm findings=findings impression=impression advice=advice urgent=urgent/>
                                    <div class="section field">
                                        <label for="rad-why">"Why are you changing it?"</label>
                                        <input id="rad-why" class="input" prop:value=move || reason.get() on:input=move |ev| reason.set(event_target_value(&ev))/>
                                    </div>
                                </Show>
                                <div class="section lab-foot">
                                    {report_id.clone().map(|rid| view! {
                                        <button class="btn" on:click=move |_| prints::print_report(format!("/radiology/reports/{rid}"), Paper::Scan, printing, error)>"Print report"</button>
                                    })}
                                    {reporter.then_some(move || if amending.get() {
                                        view! { <button class="btn primary" disabled=move || busy.get() || reason.get().trim().is_empty() || impression.get().trim().is_empty()
                                            on:click=move |_| { let mut b = report_body(); b["reason"] = json!(reason.get_untracked()); act(format!("/radiology/exams/{}/amend", id.get_value()), b); }>"Sign amended report"</button> }.into_any()
                                    } else {
                                        view! { <button class="btn" on:click=move |_| amending.set(true)>"Amend"</button> }.into_any()
                                    })}
                                </div>
                            }.into_any()
                        }
                        _ => view! { <div class="section"><p class="muted small">{if s1 == "cancelled" { "Cancelled." } else { "Booked. The scan desk starts it." }}</p></div> }.into_any(),
                    }}
                }
            })}
        </section>
    }
}

#[component]
fn ReportForm(findings: RwSignal<String>, impression: RwSignal<String>, advice: RwSignal<String>, urgent: RwSignal<bool>) -> impl IntoView {
    view! {
        <div class="section">
            <div class="field">
                <label for="rad-find">"Findings"</label>
                <textarea id="rad-find" class="input" rows="9" prop:value=move || findings.get() on:input=move |ev| findings.set(event_target_value(&ev))></textarea>
            </div>
            <div class="fields">
                <div class="field">
                    <label for="rad-imp">"Impression"</label>
                    <input id="rad-imp" class="input" prop:value=move || impression.get() on:input=move |ev| impression.set(event_target_value(&ev))/>
                </div>
                <div class="field">
                    <label for="rad-adv">"Advice (optional)"</label>
                    <input id="rad-adv" class="input" prop:value=move || advice.get() on:input=move |ev| advice.set(event_target_value(&ev))/>
                </div>
            </div>
            <label class="check"><input type="checkbox" prop:checked=move || urgent.get() on:change=move |ev| urgent.set(event_target_checked(&ev))/>"Urgent — tell the doctor now"</label>
        </div>
    }
}

/// Walk-in or outside referral: patient, scans, who sent them, urgent; register (bill due) or register and take cash.
#[component]
fn NewScan(on_close: Callback<Option<String>>) -> impl IntoView {
    let senior = role(&["radiologist"]);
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
    let notes = RwSignal::new(String::new());
    let urgent = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    spawn_local(async move {
        if let Ok(c) = api::get::<Data<Vec<CatalogTest>>>("/radiology/catalog").await {
            catalog.set(c.data);
        }
        if let Ok(r) = api::get::<Data<Vec<Referrer>>>("/radiology/referring-doctors").await {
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
                        "patient_id": p.id, "scans": chosen.get_untracked().iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
                        "referring_doctor_id": known.as_ref().map(|k| k.id.clone()),
                        "referring_doctor_name": if known.is_none() && !sent.trim().is_empty() { Some(sent.trim().to_string()) } else { None },
                        "urgent": urgent.get_untracked(), "clinical_notes": notes.get_untracked(),
                        "payment": if pay { Some(json!({"method": "cash"})) } else { None },
                    });
                    api::post::<Data<Value>>("/radiology/orders", body).await.map(|d| d.data["exam_id"].as_str().map(String::from))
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
        <Sheet title="New scan" on_close=Callback::new(move |_| on_close.run(None))>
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
                                <label for="rad-psearch">"Find the patient"</label>
                                <input id="rad-psearch" class="input" autocomplete="off" placeholder="Name, phone or MRN" prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))/>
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
                                <div class="field"><label for="rad-nname">"Name"</label>
                                    <input id="rad-nname" class="input" autocomplete="off" prop:value=move || new_name.get() on:input=move |ev| new_name.set(event_target_value(&ev))/></div>
                                <div class="field"><label for="rad-nphone">"Phone"</label>
                                    <input id="rad-nphone" class="input" inputmode="tel" autocomplete="off" prop:value=move || new_phone.get() on:input=move |ev| new_phone.set(event_target_value(&ev))/></div>
                                <div class="field"><label for="rad-nage">"Age"</label>
                                    <input id="rad-nage" class="input" inputmode="numeric" autocomplete="off" prop:value=move || new_age.get() on:input=move |ev| new_age.set(event_target_value(&ev))/></div>
                            </div>
                        </div>
                    }.into_any(),
                }}
                <fieldset class="field">
                    <legend class="label">"Scans"</legend>
                    <TestPicker catalog=catalog chosen=chosen placeholder="Add a scan, e.g. X-ray chest" label="Add a scan"/>
                </fieldset>
                <div class="field">
                    <label for="rad-sent">"Sent by (outside doctor)"</label>
                    <input id="rad-sent" class="input" list="rad-referrers" autocomplete="off" placeholder="Leave empty for self" prop:value=move || sent_by.get() on:input=move |ev| sent_by.set(event_target_value(&ev))/>
                    <datalist id="rad-referrers">{move || referrers.get().into_iter().map(|r| view! { <option value=r.name.clone()></option> }).collect_view()}</datalist>
                </div>
                <div class="field">
                    <label for="rad-why-scan">"Why (optional)"</label>
                    <input id="rad-why-scan" class="input" placeholder="e.g. Pain right upper abdomen" prop:value=move || notes.get() on:input=move |ev| notes.set(event_target_value(&ev))/>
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

/// The scan's pictures, PDFs and DICOM files; staff add them while scanning and until the report is signed.
#[component]
fn Images(exam: String, images: Vec<Image>, can_change: bool, on_change: Callback<()>) -> impl IntoView {
    let exam = StoredValue::new(exam);
    let busy = RwSignal::new(None::<String>);
    let error = RwSignal::new(None::<String>);
    let add = move |ev: web_sys::Event| {
        let input = event_target::<web_sys::HtmlInputElement>(&ev);
        let Some(list) = input.files() else { return };
        let files: Vec<web_sys::File> = (0..list.length()).filter_map(|i| list.get(i)).collect();
        error.set(None);
        spawn_local(async move {
            let n = files.len();
            for (i, f) in files.iter().enumerate() {
                busy.set(Some(format!("Adding {} of {n}…", i + 1)));
                if f.size() > 20.0 * 1024.0 * 1024.0 {
                    error.set(Some(format!("{} is larger than 20 MB", f.name())));
                    break;
                }
                if let Err(e) = api::upload::<Data<Value>>(&format!("/radiology/exams/{}/images?name={}", exam.get_value(), q(&f.name())), f).await {
                    error.set(Some(format!("{}: {e}", f.name())));
                    break;
                }
            }
            busy.set(None);
            input.set_value("");
            if error.get_untracked().is_none() {
                on_change.run(());
            }
        });
    };
    let size = |b: i64| if b >= 1_048_576 { format!("{}.{} MB", b / 1_048_576, b % 1_048_576 * 10 / 1_048_576) } else { format!("{} KB", (b / 1024).max(1)) };
    view! {
        <div class="section">
            <h3>"Images"</h3>
            <ErrorNote error=error/>
            {(!images.is_empty()).then(|| view! {
                <div class="list picks">
                    {images.into_iter().map(|i| {
                        let (a, b) = (i.id.clone(), i.id.clone());
                        let kind = match i.mime.as_str() { "application/pdf" => "PDF", "application/dicom" => "DICOM", _ => "Image" };
                        view! {
                            <div class="li">
                                <span class="grow">{i.title.clone()}<div class="sub">{format!("{kind}, {}", size(i.size))}</div></span>
                                <button class="btn small" on:click=move |_| open_image(a.clone(), error)>"Open"</button>
                                {can_change.then(|| view! { <button class="btn small ghost" on:click=move |_| {
                                    let b = b.clone();
                                    spawn_local(async move {
                                        match api::post::<Value>(&format!("/radiology/images/{b}/remove"), json!({})).await {
                                            Ok(_) => on_change.run(()),
                                            Err(e) => error.set(Some(e)),
                                        }
                                    });
                                }>"Take off"</button> })}
                            </div>
                        }
                    }).collect_view()}
                </div>
            })}
            {can_change.then(|| view! {
                <label class="btn small file-btn"><Icon name="plus"/>{move || busy.get().unwrap_or_else(|| "Add images".into())}
                    <input type="file" multiple=true accept=".jpg,.jpeg,.png,.webp,.pdf,.dcm,.dicom,application/dicom" disabled=move || busy.get().is_some() on:change=add/>
                </label>
                <p class="muted small">"JPG, PNG, WebP, PDF or DICOM, up to 20 MB each."</p>
            })}
        </div>
    }
}
