//! Bookings (mock-up docs/mockups/bookings.html): one day at a time, New booking (patient, doctor, day and time),
//! the booking's details (Confirm, Check in, Reschedule, No-show, Cancel booking), Cancel bookings for a doctor's
//! morning or day, the waitlist and booking requests.

use crate::api::{self, Data, q};
use crate::app::Ctx;
use crate::model::{Patient, Practitioner};
use crate::util::clock;
use clinicflow_domain::Paise;
use clinicflow_domain::booking::{Day, add_days, weekday};
use clinicflow_domain::booking_steps::Answer;
use clinicflow_ui_kit::{Badge, Chips, Empty, ErrorNote, Filter, FilterBar, Icon};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Booking {
    pub id: String,
    pub appointment_no: String,
    pub clinic_id: String,
    pub clinic_name: String,
    pub practitioner_id: String,
    pub doctor_name: String,
    pub patient_id: String,
    pub patient_name: String,
    pub mrn: String,
    pub phone: Option<String>,
    pub age: Option<i64>,
    pub starts_at: String,
    pub token: Option<String>,
    pub status: String,
    pub source: String,
    pub visit_type: String,
    pub notes: Option<String>,
    pub cancellation_reason: Option<String>,
    #[serde(default)]
    pub hold_expires_at: Option<i64>,
    #[serde(default)]
    pub paid_in_advance: Option<i64>,
    #[serde(default)]
    pub answers: Vec<Answer>,
}

impl Booking {
    fn when(&self) -> String {
        self.token.clone().unwrap_or_else(|| time_text(self.starts_at.get(11..16).unwrap_or("")))
    }
    fn date(&self) -> String {
        self.starts_at.get(..10).unwrap_or_default().to_owned()
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Default)]
struct Summary {
    unconfirmed: i64,
    waitlist: i64,
    requests: i64,
}

#[derive(Clone, Debug, Deserialize)]
struct DayReply {
    data: Vec<Booking>,
    date: String,
    summary: Summary,
    doctors: Vec<Practitioner>,
    can_change: bool,
    closed: Vec<Closure>,
}

/// A day, some days or part of a day the clinic is closed (set in Settings › Clinics).
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(crate) struct Closure {
    pub id: String,
    pub starts_at: String,
    pub ends_at: String,
    pub reason: String,
    pub cancelled_count: i64,
}

impl Closure {
    /// "Fri 25 Dec", "Fri 25 Dec to Sun 27 Dec", "Fri 25 Dec, 2:00 pm to 5:00 pm".
    pub fn when(&self) -> String {
        let cut = |s: &str| s.split_once('T').map(|(d, t)| (d.to_owned(), t.to_owned())).unwrap_or_default();
        let ((d1, t1), (d2, t2)) = (cut(&self.starts_at), cut(&self.ends_at));
        match (d1 == d2, t1 == "00:00" && t2 == "23:59") {
            (true, true) => day_text(&d1),
            (true, false) => format!("{}, {} to {}", day_text(&d1), time_text(&t1), time_text(&t2)),
            _ => format!("{} to {}", day_text(&d1), day_text(&d2)),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct HistoryRow {
    to_status: String,
    reason: Option<String>,
    user_name: Option<String>,
    created_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Waiting {
    id: String,
    clinic_id: String,
    practitioner_id: Option<String>,
    doctor_name: Option<String>,
    patient_id: String,
    patient_name: String,
    mrn: String,
    preferred_from: String,
    preferred_to: String,
    preferred_time: String,
    status: String,
    offered_starts_at: Option<String>,
    created_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct BookingRequest {
    id: String,
    clinic_id: String,
    practitioner_id: String,
    doctor_name: String,
    patient_id: String,
    patient_name: String,
    mrn: String,
    preferred_date: String,
    period: String,
    source: String,
    #[serde(default)]
    answers: Vec<Answer>,
}

/// `09:20` → `9:20 am`.
pub fn time_text(t: &str) -> String {
    let (h, m) = t.split_once(':').unwrap_or(("0", "00"));
    let h: u32 = h.parse().unwrap_or(0);
    let (h12, ap) = match h {
        0 => (12, "am"),
        1..=11 => (h, "am"),
        12 => (12, "pm"),
        _ => (h - 12, "pm"),
    };
    format!("{h12}:{m} {ap}")
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEK: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// `2026-12-24` → `Thu 24 Dec`.
pub fn day_text(d: &str) -> String {
    let w = weekday(d).map(|w| WEEK[(w - 1) as usize]).unwrap_or("");
    let m = d.get(5..7).and_then(|m| m.parse::<usize>().ok()).and_then(|m| MONTHS.get(m.wrapping_sub(1))).copied().unwrap_or("");
    let day = d.get(8..10).map(|x| x.trim_start_matches('0')).unwrap_or("");
    format!("{w} {day} {m}")
}

/// "1 booking", "3 bookings".
fn bookings_n(n: usize) -> String {
    if n == 1 { "1 booking".into() } else { format!("{n} bookings") }
}

fn status_badge(s: &str) -> (&'static str, &'static str) {
    match s {
        "pending_payment" => ("warn", "Waiting for payment"),
        "booked" => ("", "Booked"),
        "confirmed" => ("info", "Confirmed"),
        "checked_in" => ("ok", "Arrived"),
        "completed" => ("ok", "Done"),
        "no_show" => ("warn", "No-show"),
        "cancelled" => ("bad", "Cancelled"),
        _ => ("", "—"),
    }
}

fn source_text(s: &str) -> &'static str {
    match s {
        "public_web" => "Online",
        "whatsapp" => "WhatsApp",
        "patient_portal" => "Patient app",
        "api" => "API",
        _ => "Front desk",
    }
}

fn part_text(p: &str) -> &'static str {
    match p {
        "morning" => "Morning",
        "afternoon" => "Afternoon",
        "evening" => "Evening",
        _ => "Any time",
    }
}

fn doctor_key(d: &Practitioner) -> String {
    format!("{}|{}", d.id, d.clinic_id)
}

fn split_key(k: &str) -> (String, String) {
    let (a, b) = k.split_once('|').unwrap_or((k, ""));
    (a.to_owned(), b.to_owned())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Day,
    Waitlist,
    Requests,
}

/// What New booking starts from.
#[derive(Clone, Default)]
struct Start {
    patient: Option<(String, String, String)>,
    doctor: Option<String>,
    date: Option<String>,
    request_id: Option<String>,
    waitlist_id: Option<String>,
    /// Reschedule this booking (patient and doctor fixed).
    moving: Option<Booking>,
}

#[component]
pub fn Bookings() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let date = RwSignal::new(String::new());
    let today = RwSignal::new(String::new());
    let doctor = RwSignal::new(String::new());
    let status = RwSignal::new(String::new());
    let reply = RwSignal::new(None::<DayReply>);
    let error = RwSignal::new(None::<String>);
    let tab = RwSignal::new(Tab::Day);
    let new_booking = RwSignal::new(None::<Start>);
    let open = RwSignal::new(None::<String>);
    let bulk = RwSignal::new(false);
    let reload = RwSignal::new(0u32);

    Effect::new(move |_| {
        reload.track();
        let d = date.get();
        let doc = doctor.get();
        spawn_local(async move {
            let mut path = format!("/bookings?date={}", q(&d));
            if !doc.is_empty() {
                path.push_str(&format!("&doctor={}", q(&split_key(&doc).0)));
            }
            match api::get::<DayReply>(&path).await {
                Ok(r) => {
                    if d.is_empty() {
                        today.set(r.date.clone());
                        date.set(r.date.clone());
                    }
                    error.set(None);
                    reply.set(Some(r));
                }
                Err(e) => {
                    ctx.check(&e);
                    error.set(Some(e));
                }
            }
        });
    });
    let refresh = move || reload.update(|n| *n += 1);
    let doctors = Signal::derive(move || reply.get().map(|r| r.doctors).unwrap_or_default());
    let can_change = Signal::derive(move || reply.get().is_some_and(|r| r.can_change));
    let shift = move |n: i64| {
        if let Some(d) = add_days(&date.get_untracked(), n) {
            date.set(d);
        }
    };
    let day_name = move || {
        let d = date.get();
        let t = today.get();
        let rel = if d == t {
            "Today, "
        } else if add_days(&t, 1).as_deref() == Some(d.as_str()) {
            "Tomorrow, "
        } else {
            ""
        };
        format!("{rel}{}", day_text(&d))
    };
    let count = move |s: &str| reply.get().map(|r| r.data.iter().filter(|b| s.is_empty() || b.status == s).count()).unwrap_or(0);
    let doctor_options = Signal::derive(move || {
        let mut opts = vec![(String::new(), "All doctors".to_owned())];
        opts.extend(doctors.get().into_iter().map(|d| (doctor_key(&d), d.name)));
        opts
    });
    let status_options = Signal::derive(move || {
        [
            ("", "Any status"),
            ("pending_payment", "Waiting for payment"),
            ("booked", "Booked"),
            ("confirmed", "Confirmed"),
            ("checked_in", "Arrived"),
            ("completed", "Done"),
            ("no_show", "No-show"),
            ("cancelled", "Cancelled"),
        ]
        .into_iter()
        .filter(|(k, _)| *k != "pending_payment" || count(k) > 0)
        .map(|(k, t)| (k.to_owned(), format!("{t} ({})", count(k))))
        .collect::<Vec<_>>()
    });

    view! {
        <div class="page">
            <div class="toolbar tab-line">
                <div class="tabs grow" role="group" aria-label="Show">
                    <button class="tab" class:on=move || tab.get() == Tab::Day on:click=move |_| tab.set(Tab::Day)>"Bookings"</button>
                    <button class="tab" class:on=move || tab.get() == Tab::Waitlist on:click=move |_| tab.set(Tab::Waitlist)>
                        "Waitlist"<span class="count">{move || reply.get().map(|r| r.summary.waitlist).unwrap_or(0)}</span>
                    </button>
                    <button class="tab" class:on=move || tab.get() == Tab::Requests on:click=move |_| tab.set(Tab::Requests)>
                        "Requests"<span class="count">{move || reply.get().map(|r| r.summary.requests).unwrap_or(0)}</span>
                    </button>
                </div>
                {move || can_change.get().then(|| view! {
                    <button class="btn" on:click=move |_| bulk.set(true)>"Cancel bookings"</button>
                    <button class="btn primary" on:click=move |_| new_booking.set(Some(Start { date: Some(date.get_untracked()), ..Default::default() }))><Icon name="plus"/>"New booking"</button>
                })}
            </div>
            <ErrorNote error=error/>
            {move || match tab.get() {
                Tab::Waitlist => view! { <WaitlistTab can_change=can_change on_book=Callback::new(move |s: Start| new_booking.set(Some(s))) reload=reload/> }.into_any(),
                Tab::Requests => view! { <RequestsTab can_change=can_change on_book=Callback::new(move |s: Start| new_booking.set(Some(s))) reload=reload/> }.into_any(),
                Tab::Day => view! {
                    <FilterBar filters=vec![Filter::choice("Doctor", doctor, doctor_options), Filter::choice("Status", status, status_options)]>
                        <div class="day">
                            <button class="btn icon" aria-label="Previous day" on:click=move |_| shift(-1)>"‹"</button>
                            <input class="input" type="date" aria-label="Choose a date" prop:value=move || date.get() on:change=move |ev| date.set(event_target_value(&ev))/>
                            <button class="btn icon" aria-label="Next day" on:click=move |_| shift(1)>"›"</button>
                            <strong class="wide-only">{day_name}</strong>
                            {move || (date.get() != today.get()).then(|| view! { <button class="btn small wide-only" on:click=move |_| date.set(today.get_untracked())>"Back to today"</button> })}
                        </div>
                    </FilterBar>
                    // On a phone the line above has room for the day box only.
                    <div class="day-line spread"><strong>{day_name}</strong>
                        {move || (date.get() != today.get()).then(|| view! { <button class="btn small" on:click=move |_| date.set(today.get_untracked())>"Back to today"</button> })}
                    </div>
                    {move || reply.get().map(|r| {
                        let mut bits = vec![];
                        if r.summary.unconfirmed > 0 { bits.push(format!("{} upcoming not yet confirmed", r.summary.unconfirmed)); }
                        if r.summary.waitlist > 0 { bits.push(format!("{} on the waitlist", r.summary.waitlist)); }
                        if r.summary.requests > 0 { bits.push(format!("{} booking requests waiting for a time", r.summary.requests)); }
                        (!bits.is_empty()).then(|| view! { <p class="muted small">{bits.join(", ")}</p> })
                    })}
                    {move || reply.get().map(|r| r.closed.into_iter().map(|c| view! { <p class="note warn">{format!("Clinic closed, {}: {}", c.when(), c.reason)}</p> }).collect_view())}
                    <div class="panel" style="--cols:104px minmax(190px,1.6fr) minmax(150px,1.2fr) 100px 100px 150px 250px;--cols-m:104px minmax(150px,1fr) 140px 220px">
                        <div class="thead" aria-hidden="true"><span>"Time"</span><span>"Patient"</span><span class="lg">"Doctor"</span><span class="lg">"Visit"</span><span class="lg">"Booked by"</span><span>"Status"</span><span></span></div>
                        <div role="list">
                            {move || {
                                let Some(r) = reply.get() else { return super::settings::loading() };
                                let s = status.get();
                                let list: Vec<Booking> = r.data.into_iter().filter(|b| s.is_empty() || b.status == s).collect();
                                if list.is_empty() {
                                    return view! { <Empty title="No bookings on this day" hint="Book an appointment, or share your online booking link."/> }.into_any();
                                }
                                let is_today = date.get() == today.get();
                                list.into_iter().map(|b| view! { <Row b=b is_today=is_today can_change=can_change open=open on_change=Callback::new(move |_| refresh())/> }).collect_view().into_any()
                            }}
                        </div>
                    </div>
                }.into_any(),
            }}
            {move || reply.get().is_some().then(|| view! {
                <p class="muted small">"Online booking link: " <span class="mono">{api::booking_link()}</span></p>
            })}
            {move || new_booking.get().map(|s| view! {
                <NewBooking start=s doctors=doctors on_done=Callback::new(move |_| { new_booking.set(None); refresh(); })/>
            })}
            {move || open.get().map(|id| view! {
                <Details id=id is_today=Signal::derive(move || date.get() == today.get()) can_change=can_change
                    on_move=Callback::new(move |b: Booking| { open.set(None); new_booking.set(Some(Start { date: Some(b.date()), moving: Some(b), ..Default::default() })); })
                    on_done=Callback::new(move |_| { open.set(None); refresh(); })/>
            })}
            {move || bulk.get().then(|| view! {
                <BulkCancel doctors=doctors date=date.get_untracked() on_done=Callback::new(move |_| { bulk.set(false); refresh(); })/>
            })}
        </div>
    }
}

async fn act(path: String, body: Value) -> Result<(), String> {
    api::post::<Value>(&path, body).await.map(|_| ())
}

#[component]
fn Row(b: Booking, is_today: bool, can_change: Signal<bool>, open: RwSignal<Option<String>>, on_change: Callback<()>) -> impl IntoView {
    let (tone, text) = status_badge(&b.status);
    let id = StoredValue::new(b.id.clone());
    let busy = RwSignal::new(false);
    let err = RwSignal::new(None::<String>);
    let run = move |what: &'static str| {
        busy.set(true);
        spawn_local(async move {
            let r = act(format!("/bookings/{}/{what}", id.get_value()), json!({})).await;
            busy.set(false);
            match r {
                Ok(()) => on_change.run(()),
                Err(e) => err.set(Some(e)),
            }
        });
    };
    let open_now = matches!(b.status.as_str(), "booked" | "confirmed");
    let slip = if matches!(b.status.as_str(), "cancelled" | "no_show") { "token dim" } else { "token" };
    view! {
        <div class="li trow brow" role="listitem">
            <span class=slip>{b.when()}</span>
            <button class="grow plain who" on:click=move |_| open.set(Some(id.get_value()))>
                <strong>{b.patient_name.clone()}</strong>" "<span class="mono muted small">{b.mrn.clone()}</span>
                <div class="sub side">{format!("{}, {}", b.doctor_name, if b.visit_type == "follow_up" { "follow-up" } else { "new visit" })}</div>
            </button>
            <span class="x lg">{b.doctor_name.clone()}</span>
            <span class="x lg">{if b.visit_type == "follow_up" { "Follow-up" } else { "New visit" }}</span>
            <span class="x lg">{source_text(&b.source)}</span>
            <Badge tone=tone>{text}</Badge>
            <div class="row-end">
                {(can_change.get_untracked() && b.status == "booked").then(|| view! { <button class="btn small" disabled=move || busy.get() on:click=move |_| run("confirm")>"Confirm"</button> })}
                {(is_today && open_now && super::today::may_check_in()).then(|| view! { <button class="btn small primary" disabled=move || busy.get() on:click=move |_| run("check-in")>"Check in"</button> })}
                <button class="btn small ghost" on:click=move |_| open.set(Some(id.get_value()))>"Details"</button>
            </div>
            <ErrorNote error=err/>
        </div>
    }
}

fn dialog_open(node: NodeRef<leptos::html::Dialog>) {
    Effect::new(move |_| {
        if let Some(d) = node.get() {
            let _ = d.show_modal();
        }
    });
}

#[derive(Deserialize, Clone)]
struct DetailReply {
    data: Booking,
    history: Vec<HistoryRow>,
}

#[component]
fn Details(id: String, is_today: Signal<bool>, can_change: Signal<bool>, on_move: Callback<Booking>, on_done: Callback<()>) -> impl IntoView {
    let may_check_in = super::today::may_check_in();
    let d = RwSignal::new(None::<DetailReply>);
    let err = RwSignal::new(None::<String>);
    let cancelling = RwSignal::new(false);
    let reason = RwSignal::new("Patient asked to cancel".to_owned());
    let busy = RwSignal::new(false);
    let id = StoredValue::new(id);
    spawn_local(async move {
        match api::get::<DetailReply>(&format!("/bookings/{}", id.get_value())).await {
            Ok(r) => d.set(Some(r)),
            Err(e) => err.set(Some(e)),
        }
    });
    let run = move |what: &'static str, body: Value| {
        busy.set(true);
        spawn_local(async move {
            let r = act(format!("/bookings/{}/{what}", id.get_value()), body).await;
            busy.set(false);
            match r {
                Ok(()) => on_done.run(()),
                Err(e) => err.set(Some(e)),
            }
        });
    };
    let sheet = NodeRef::<leptos::html::Dialog>::new();
    dialog_open(sheet);
    view! {
        <dialog class="sheet" node_ref=sheet aria-labelledby="bk-title" on:close=move |_| on_done.run(())>
            <div class="sheet-head">
                <h2 id="bk-title">"Booking"</h2>
                <button class="btn icon ghost" aria-label="Close" on:click=move |_| on_done.run(())><Icon name="close"/></button>
            </div>
            <div class="sheet-body">
                {move || d.get().map(|r| {
                    let b = r.data.clone();
                    let (tone, text) = status_badge(&b.status);
                    let open_now = matches!(b.status.as_str(), "booked" | "confirmed");
                    let b2 = StoredValue::new(b.clone());
                    view! {
                        <div class="chosen">
                            <span class="token">{b.when()}</span>
                            <div class="grow"><strong>{b.patient_name.clone()}</strong><div class="muted small">{format!("{}, {}{}", b.mrn, b.phone.clone().unwrap_or_default(), b.age.map(|a| format!(", {a} y")).unwrap_or_default())}</div></div>
                            <Badge tone=tone>{text}</Badge>
                        </div>
                        {b.hold_expires_at.filter(|_| b.status == "pending_payment").map(|t| view! { <p class="note warn">{format!("The time is kept until {} for the payment.", clock(t))}</p> })}
                        <dl class="facts">
                            <div><dt>"When"</dt><dd>{format!("{}, {}", day_text(&b.date()), b.token.clone().map(|t| format!("token {t}")).unwrap_or_else(|| time_text(b.starts_at.get(11..16).unwrap_or(""))))}</dd></div>
                            <div><dt>"Doctor"</dt><dd>{format!("{}, {}", b.doctor_name, b.clinic_name)}</dd></div>
                            <div><dt>"Visit"</dt><dd>{if b.visit_type == "follow_up" { "Follow-up" } else { "New visit" }}</dd></div>
                            <div><dt>"Booked via"</dt><dd>{source_text(&b.source)}</dd></div>
                            <div><dt>"Booking no."</dt><dd class="mono">{b.appointment_no.clone()}</dd></div>
                            {b.paid_in_advance.filter(|p| *p > 0).map(|p| view! { <div><dt>"Paid in advance"</dt><dd>{Paise(p).to_string()}</dd></div> })}
                            {b.answers.iter().map(|a| view! { <div><dt>{a.question.clone()}</dt><dd>{a.answer.clone()}</dd></div> }).collect_view()}
                            {b.notes.clone().map(|n| view! { <div><dt>"Notes"</dt><dd>{n}</dd></div> })}
                            {b.cancellation_reason.clone().map(|n| view! { <div><dt>"Cancelled because"</dt><dd>{n}</dd></div> })}
                        </dl>
                        <div class="row-end">
                            {(can_change.get() && b.status == "pending_payment").then(|| view! {
                                <button class="btn" disabled=move || busy.get() on:click=move |_| run("confirm", json!({}))>"Confirm without payment"</button>
                                <button class="btn danger" on:click=move |_| cancelling.set(true)>"Cancel booking"</button>
                            })}
                            {(can_change.get() && b.status == "booked").then(|| view! { <button class="btn" disabled=move || busy.get() on:click=move |_| run("confirm", json!({}))>"Confirm"</button> })}
                            {(may_check_in && is_today.get() && (open_now || b.status == "no_show")).then(|| view! { <button class="btn primary" disabled=move || busy.get() on:click=move |_| run("check-in", json!({}))>"Check in"</button> })}
                            {(can_change.get() && open_now).then(|| view! {
                                <button class="btn" on:click=move |_| on_move.run(b2.get_value())>"Reschedule"</button>
                                {is_today.get().then(|| view! { <button class="btn" disabled=move || busy.get() on:click=move |_| run("no-show", json!({}))>"No-show"</button> })}
                                <button class="btn danger" on:click=move |_| cancelling.set(true)>"Cancel booking"</button>
                            })}
                            <button class="btn ghost" on:click=move |_| { if let Some(w) = web_sys::window() { let _ = w.print(); } }>"Print"</button>
                        </div>
                        {move || cancelling.get().then(|| view! {
                            <div class="note">
                                <strong>"Cancel this booking?"</strong>
                                <p class="muted small">"The time is offered to the waitlist."</p>
                                <Chips options=["Patient asked to cancel", "Doctor unavailable", "Booked twice"].into_iter().map(|s| (s.to_owned(), s.to_owned())).collect() selected=reason label="Cancelled because"/>
                                <div class="row-end">
                                    <button class="btn" on:click=move |_| cancelling.set(false)>"Keep booking"</button>
                                    <button class="btn danger" disabled=move || busy.get() on:click=move |_| run("cancel", json!({"reason": reason.get_untracked()}))>"Yes, cancel"</button>
                                </div>
                            </div>
                        })}
                        <div>
                            <span class="label">"History"</span>
                            <div class="list">
                                {r.history.into_iter().map(|h| view! {
                                    <div class="li"><span class="grow">{status_badge(&h.to_status).1}{h.reason.map(|r| format!(" — {r}")).unwrap_or_default()}</span><span class="sub">{format!("{} {}", h.user_name.unwrap_or_default(), clock(h.created_at))}</span></div>
                                }).collect_view()}
                            </div>
                        </div>
                    }
                })}
                <ErrorNote error=err/>
            </div>
        </dialog>
    }
}

/// New booking, Give a time (request), Book (waitlist) and Reschedule.
#[component]
fn NewBooking(start: Start, doctors: Signal<Vec<Practitioner>>, on_done: Callback<()>) -> impl IntoView {
    let moving = StoredValue::new(start.moving.clone());
    let picked = RwSignal::new(start.moving.as_ref().map(|b| (b.patient_id.clone(), b.patient_name.clone(), b.mrn.clone())).or(start.patient.clone()));
    let first_doc = start
        .moving
        .as_ref()
        .map(|b| format!("{}|{}", b.practitioner_id, b.clinic_id))
        .or(start.doctor.clone())
        .or_else(|| doctors.get_untracked().first().map(doctor_key))
        .unwrap_or_default();
    let doctor = RwSignal::new(first_doc);
    let date = RwSignal::new(start.date.clone().unwrap_or_default());
    let day = RwSignal::new(None::<Day>);
    let time = RwSignal::new(None::<(String, bool)>);
    let visit = RwSignal::new(start.moving.as_ref().map(|b| b.visit_type.clone()).unwrap_or_else(|| "new".into()));
    let notes = RwSignal::new(String::new());
    let search = RwSignal::new(String::new());
    let found = RwSignal::new(Vec::<Patient>::new());
    let err = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let waited = RwSignal::new(false);
    let ids = StoredValue::new((start.request_id.clone(), start.waitlist_id.clone()));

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
    Effect::new(move |_| {
        let (doc, clinic) = split_key(&doctor.get());
        let d = date.get();
        time.set(None);
        day.set(None);
        if doc.is_empty() || d.is_empty() {
            return;
        }
        spawn_local(async move {
            match api::get::<Data<Day>>(&format!("/bookings/availability?doctor={}&clinic={}&date={}", q(&doc), q(&clinic), q(&d))).await {
                Ok(r) => day.set(Some(r.data)),
                Err(e) => err.set(Some(e)),
            }
        });
    });

    let save = move |_| {
        let Some((pid, _, _)) = picked.get_untracked() else { return };
        let Some((t, token)) = time.get_untracked() else { return };
        let (doc, clinic) = split_key(&doctor.get_untracked());
        let (req, wait) = ids.get_value();
        busy.set(true);
        err.set(None);
        spawn_local(async move {
            let slot = if token { json!({"session": t}) } else { json!({"time": t}) };
            let r = match moving.get_value() {
                Some(b) => {
                    let mut body = json!({"date": date.get_untracked(), "practitioner_id": doc});
                    if let Some(o) = body.as_object_mut() {
                        o.extend(slot.as_object().cloned().unwrap_or_default());
                    }
                    act(format!("/bookings/{}/reschedule", b.id), body).await
                }
                None => {
                    let mut body = json!({"patient_id": pid, "practitioner_id": doc, "clinic_id": clinic, "date": date.get_untracked(), "visit_type": visit.get_untracked(),
                        "notes": notes.get_untracked(), "request_id": req, "waitlist_id": wait, "idempotency_key": format!("{}", js_sys::Math::random())});
                    if let Some(o) = body.as_object_mut() {
                        o.extend(slot.as_object().cloned().unwrap_or_default());
                    }
                    act("/bookings".into(), body).await
                }
            };
            busy.set(false);
            match r {
                Ok(()) => on_done.run(()),
                Err(e) => err.set(Some(e)),
            }
        });
    };
    let wait = move |part: &'static str| {
        let Some((pid, _, _)) = picked.get_untracked() else { return };
        let (doc, clinic) = split_key(&doctor.get_untracked());
        spawn_local(async move {
            match act(
                "/waitlist".into(),
                json!({"clinic_id": clinic, "practitioner_id": doc, "patient_id": pid, "from_date": date.get_untracked(), "time": part}),
            )
            .await
            {
                Ok(()) => waited.set(true),
                Err(e) => err.set(Some(e)),
            }
        });
    };
    let shift = move |n: i64| {
        if let Some(d) = add_days(&date.get_untracked(), n) {
            date.set(d);
        }
    };
    let title = if start.moving.is_some() {
        "Move booking"
    } else if start.request_id.is_some() {
        "Give a time"
    } else {
        "New booking"
    };
    let sheet = NodeRef::<leptos::html::Dialog>::new();
    dialog_open(sheet);
    view! {
        <dialog class="sheet" node_ref=sheet aria-labelledby="nb-title" on:close=move |_| on_done.run(())>
            <div class="sheet-head">
                <h2 id="nb-title">{title}</h2>
                <button class="btn icon ghost" aria-label="Close" on:click=move |_| on_done.run(())><Icon name="close"/></button>
            </div>
            <div class="sheet-body">
                {move || moving.get_value().map(|b| view! { <p class="muted small">{format!("Now at {}, {}", day_text(&b.date()), b.when())}</p> })}
                <div>
                    <span class="label">"Patient"</span>
                    {move || match picked.get() {
                        Some((_, name, mrn)) => view! {
                            <div class="chosen">
                                <div class="grow"><strong>{name}</strong>" "<span class="mono muted small">{mrn}</span></div>
                                {moving.get_value().is_none().then(|| view! { <button class="btn small" on:click=move |_| picked.set(None)>"Change"</button> })}
                            </div>
                        }.into_any(),
                        None => view! {
                            <div class="field">
                                <input class="input" aria-label="Find the patient" autocomplete="off" placeholder="Name, phone or MRN" prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))/>
                            </div>
                            <div class="results list">
                                {move || found.get().into_iter().map(|p| {
                                    let v = (p.id.clone(), p.name.clone(), p.mrn.clone());
                                    view! {
                                        <button class="li" on:click=move |_| picked.set(Some(v.clone()))>
                                            <strong class="grow clip">{p.name.clone()}</strong>
                                            <span class="sub">{format!("{} {}", p.mrn, p.phone.clone().unwrap_or_default())}</span>
                                        </button>
                                    }
                                }).collect_view()}
                            </div>
                            <p class="muted small">"New patients: register them under Patients first."</p>
                        }.into_any(),
                    }}
                </div>
                <div>
                    <span class="label">"Doctor"</span>
                    {move || view! { <Chips options=doctors.get().into_iter().map(|d| (doctor_key(&d), d.name)).collect() selected=doctor label="Doctor"/> }}
                </div>
                <div>
                    <span class="label">"Day and time"</span>
                    <div class="day">
                        <button class="btn icon" aria-label="Previous day" on:click=move |_| shift(-1)>"‹"</button>
                        <input class="input" type="date" aria-label="Choose a date" prop:value=move || date.get() on:change=move |ev| date.set(event_target_value(&ev))/>
                        <button class="btn icon" aria-label="Next day" on:click=move |_| shift(1)>"›"</button>
                        <span class="muted small">{move || day.get().map(|d| format!("{} free", d.free)).unwrap_or_default()}</span>
                    </div>
                    {move || match day.get() {
                        None if !doctor.get().is_empty() => super::settings::loading(),
                        None => view! { <p class="muted small">"Choose a doctor to see free times."</p> }.into_any(),
                        Some(d) if d.slots.is_empty() && d.tokens.is_empty() => view! { <p class="muted small">"The doctor has no hours on this day."</p> }.into_any(),
                        Some(d) => {
                            let parts = ["morning", "afternoon", "evening"];
                            view! {
                                {parts.into_iter().filter_map(|p| {
                                    let slots: Vec<_> = d.slots.iter().filter(|s| s.part == p).cloned().collect();
                                    (!slots.is_empty()).then(|| view! {
                                        <div class="label small">{part_text(p)}</div>
                                        <div class="slots" role="radiogroup" aria-label=part_text(p)>
                                            {slots.into_iter().map(|s| {
                                                let t = s.time.clone();
                                                let t2 = s.time.clone();
                                                view! {
                                                    <button type="button" role="radio" class="slot" disabled=!s.free
                                                        class:on=move || time.get().is_some_and(|(x, tok)| !tok && x == t)
                                                        aria-checked=move || time.get().is_some_and(|(x, tok)| !tok && x == t2).to_string()
                                                        on:click=move |_| time.set(Some((s.time.clone(), false)))>{time_text(&s.time)}</button>
                                                }
                                            }).collect_view()}
                                        </div>
                                    })
                                }).collect_view()}
                                {d.tokens.iter().cloned().map(|t| {
                                    let st = t.start.clone();
                                    let label = format!("{} tokens {}–{}, {}, your token will be {}{}",
                                        part_text(&t.part), time_text(&t.start), time_text(&t.end),
                                        match t.left { Some(0) => "Full".to_owned(), Some(n) => format!("{n} left"), None => "open".to_owned() }, t.marker, t.next);
                                    view! {
                                        <div class="slots"><button type="button" role="radio" class="slot" disabled=!t.open
                                            class:on=move || time.get().is_some_and(|(x, tok)| tok && x == st)
                                            on:click=move |_| time.set(Some((t.start.clone(), true)))>{label}</button></div>
                                    }
                                }).collect_view()}
                                {(d.free == 0 && moving.get_value().is_none()).then(|| view! {
                                    <div class="note">
                                        {d.closed.clone().map(|c| view! { <p><strong>{format!("Clinic closed: {c}")}</strong></p> })}
                                        <p>"No free slots on this day. Try another day or add the patient to the waitlist."</p>
                                        {move || if waited.get() {
                                            view! { <p class="muted small">"Added to the waitlist for the next 7 days."</p> }.into_any()
                                        } else {
                                            view! {
                                                <div class="row-end">
                                                    {["any", "morning", "afternoon", "evening"].into_iter().map(|p| view! {
                                                        <button class="btn small" disabled=move || picked.get().is_none() on:click=move |_| wait(p)>{format!("Waitlist, {}", part_text(p))}</button>
                                                    }).collect_view()}
                                                </div>
                                            }.into_any()
                                        }}
                                    </div>
                                })}
                            }.into_any()
                        }
                    }}
                </div>
                {move || moving.get_value().is_none().then(|| view! {
                    <div>
                        <Chips options=vec![("new".into(), "New visit".into()), ("follow_up".into(), "Follow-up".into())] selected=visit label="Visit"/>
                        <div class="field">
                            <label for="bk-notes">"Notes"</label>
                            <input id="bk-notes" class="input" placeholder="Anything the doctor or desk should know" prop:value=move || notes.get() on:input=move |ev| notes.set(event_target_value(&ev))/>
                        </div>
                    </div>
                })}
                <ErrorNote error=err/>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_done.run(())>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() || picked.get().is_none() || time.get().is_none() on:click=save>
                    {move || match time.get() {
                        Some((t, false)) => format!("{} {}", if moving.get_value().is_some() { "Move to" } else { "Book" }, time_text(&t)),
                        Some((_, true)) => if moving.get_value().is_some() { "Move to this session".into() } else { "Book a token".into() },
                        None => "Book".into(),
                    }}
                </button>
            </div>
        </dialog>
    }
}

#[derive(Deserialize, Clone)]
struct Preview {
    cancel: Vec<Booking>,
    skipped: usize,
}

#[component]
fn BulkCancel(doctors: Signal<Vec<Practitioner>>, date: String, on_done: Callback<()>) -> impl IntoView {
    let doctor = RwSignal::new(doctors.get_untracked().first().map(doctor_key).unwrap_or_default());
    let date = RwSignal::new(date);
    let part = RwSignal::new("morning".to_owned());
    let reason = RwSignal::new("Doctor called for an emergency".to_owned());
    let block = RwSignal::new(true);
    let preview = RwSignal::new(None::<Preview>);
    let sure = RwSignal::new(false);
    let done = RwSignal::new(None::<usize>);
    let err = RwSignal::new(None::<String>);
    let body = move || {
        let (doc, clinic) = split_key(&doctor.get_untracked());
        json!({"practitioner_id": doc, "clinic_id": clinic, "date": date.get_untracked(), "part": part.get_untracked(), "reason": reason.get_untracked(), "block": block.get_untracked()})
    };
    Effect::new(move |_| {
        doctor.track();
        date.track();
        part.track();
        sure.set(false);
        preview.set(None);
        spawn_local(async move {
            match api::post::<Data<Preview>>("/bookings/bulk-cancel/preview", body()).await {
                Ok(p) => preview.set(Some(p.data)),
                Err(e) => err.set(Some(e)),
            }
        });
    });
    let go = move |_| {
        spawn_local(async move {
            match api::post::<Data<Value>>("/bookings/bulk-cancel", body()).await {
                Ok(_) => done.set(Some(preview.get_untracked().map(|p| p.cancel.len()).unwrap_or(0))),
                Err(e) => err.set(Some(e)),
            }
        });
    };
    let n = move || preview.get().map(|p| p.cancel.len()).unwrap_or(0);
    let sheet = NodeRef::<leptos::html::Dialog>::new();
    dialog_open(sheet);
    view! {
        <dialog class="sheet" node_ref=sheet aria-labelledby="bc-title" on:close=move |_| on_done.run(())>
            <div class="sheet-head">
                <h2 id="bc-title">"Cancel bookings"</h2>
                <button class="btn icon ghost" aria-label="Close" on:click=move |_| on_done.run(())><Icon name="close"/></button>
            </div>
            <div class="sheet-body">
                {move || match done.get() {
                    Some(n) => view! {
                        <div class="done"><strong>{format!("{} cancelled", bookings_n(n))}</strong>
                        {block.get_untracked().then(|| view! { <p class="muted small">"New bookings are stopped for this time."</p> })}
                        <p class="muted small">"Patients with a phone number get a WhatsApp message, if WhatsApp is connected. For something urgent, call them from the list below."</p></div>
                    }.into_any(),
                    None => view! {
                        <div>
                            <span class="label">"Doctor"</span>
                            {move || view! { <Chips options=doctors.get().into_iter().map(|d| (doctor_key(&d), d.name)).collect() selected=doctor label="Doctor"/> }}
                        </div>
                        <div class="field">
                            <label for="bc-day">"Day"</label>
                            <input id="bc-day" class="input" type="date" prop:value=move || date.get() on:change=move |ev| date.set(event_target_value(&ev))/>
                        </div>
                        <div>
                            <span class="label">"Which bookings"</span>
                            <Chips options=[("morning", "Morning"), ("afternoon", "Afternoon"), ("evening", "Evening"), ("day", "Whole day")].into_iter().map(|(a, b)| (a.to_owned(), b.to_owned())).collect() selected=part label="Which bookings"/>
                        </div>
                        <p>
                            <strong>{move || format!("{} will be cancelled on {}", bookings_n(n()), day_text(&date.get()))}</strong>
                            {move || preview.get().filter(|p| p.skipped > 0).map(|p| view! { <br/><span class="muted small">{format!("{} already at the clinic — not cancelled", p.skipped)}</span> })}
                        </p>
                        <div>
                            <span class="label">"Reason patients will see"</span>
                            <Chips options=["Doctor called for an emergency", "Doctor unavailable", "Clinic closed", "Power or technical problem"].into_iter().map(|s| (s.to_owned(), s.to_owned())).collect() selected=reason label="Reason"/>
                        </div>
                        <label class="check"><input type="checkbox" prop:checked=move || block.get() on:change=move |ev| block.set(event_target_checked(&ev))/>"Stop new bookings for this time"</label>
                        {move || sure.get().then(|| view! { <p class="note">{format!("Cancel {}? This cannot be undone.", bookings_n(n()))}</p> })}
                    }.into_any(),
                }}
                <div class="list">
                    {move || preview.get().map(|p| p.cancel.into_iter().map(|b| view! {
                        <div class="li"><span class="token">{b.when()}</span><span class="grow">{b.patient_name.clone()}</span><span class="sub mono">{b.phone.clone().unwrap_or_default()}</span></div>
                    }).collect_view())}
                </div>
                <ErrorNote error=err/>
            </div>
            <div class="sheet-foot">
                {move || if done.get().is_some() {
                    view! { <button class="btn primary" on:click=move |_| on_done.run(())>"Done"</button> }.into_any()
                } else if sure.get() {
                    view! { <button class="btn" on:click=move |_| sure.set(false)>"Keep bookings"</button><button class="btn danger" on:click=go>"Yes, cancel"</button> }.into_any()
                } else {
                    view! { <button class="btn" on:click=move |_| on_done.run(())>"Keep bookings"</button>
                        <button class="btn danger" disabled=move || n() == 0 on:click=move |_| sure.set(true)>{move || format!("Cancel {}", bookings_n(n()))}</button> }.into_any()
                }}
            </div>
        </dialog>
    }
}

#[component]
fn WaitlistTab(can_change: Signal<bool>, on_book: Callback<Start>, reload: RwSignal<u32>) -> impl IntoView {
    let list = RwSignal::new(None::<Vec<Waiting>>);
    let err = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        reload.track();
        spawn_local(async move {
            match api::get::<Data<Vec<Waiting>>>("/waitlist").await {
                Ok(r) => list.set(Some(r.data)),
                Err(e) => err.set(Some(e)),
            }
        });
    });
    view! {
        <p class="muted">"Patients waiting for a slot. Freed slots are offered to them automatically."</p>
        <ErrorNote error=err/>
        <div class="panel"><div role="list">
            {move || match list.get() {
                None => super::settings::loading(),
                Some(l) if l.is_empty() => view! { <Empty title="Nobody is waiting" hint="Patients you add from a full day appear here."/> }.into_any(),
                Some(l) => l.into_iter().map(|w| {
                    let wid = StoredValue::new(w.id.clone());
                    let start = StoredValue::new(Start {
                        patient: Some((w.patient_id.clone(), w.patient_name.clone(), w.mrn.clone())),
                        doctor: w.practitioner_id.clone().map(|d| format!("{d}|{}", w.clinic_id)),
                        date: Some(w.offered_starts_at.as_deref().and_then(|s| s.get(..10)).unwrap_or(&w.preferred_from).to_owned()),
                        waitlist_id: Some(w.id.clone()),
                        ..Default::default()
                    });
                    view! {
                        <div class="li" role="listitem">
                            <span class="grow"><strong>{w.patient_name.clone()}</strong>" "<span class="mono muted small">{w.mrn.clone()}</span>
                                <div class="sub">{format!("{}, {} – {}, {}, waiting since {}", w.doctor_name.clone().unwrap_or_else(|| "Any doctor".into()), day_text(&w.preferred_from), day_text(&w.preferred_to), part_text(&w.preferred_time), crate::util::ago(w.created_at))}</div></span>
                            {w.offered_starts_at.clone().filter(|_| w.status == "offered").map(|o| view! { <Badge tone="warn">{format!("Offered {}, {}", day_text(&o[..10]), time_text(o.get(11..16).unwrap_or("")))}</Badge> })}
                            {can_change.get_untracked().then(|| view! {
                                <div class="row-end">
                                    <button class="btn small primary" on:click=move |_| on_book.run(start.get_value())>"Book"</button>
                                    <button class="btn small" on:click=move |_| spawn_local(async move {
                                        match act(format!("/waitlist/{}/remove", wid.get_value()), json!({})).await { Ok(()) => reload.update(|n| *n += 1), Err(e) => err.set(Some(e)) }
                                    })>"Remove"</button>
                                </div>
                            })}
                        </div>
                    }
                }).collect_view().into_any(),
            }}
        </div></div>
    }
}

#[component]
fn RequestsTab(can_change: Signal<bool>, on_book: Callback<Start>, reload: RwSignal<u32>) -> impl IntoView {
    let list = RwSignal::new(None::<Vec<BookingRequest>>);
    let err = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        reload.track();
        spawn_local(async move {
            match api::get::<Data<Vec<BookingRequest>>>("/booking-requests").await {
                Ok(r) => list.set(Some(r.data)),
                Err(e) => err.set(Some(e)),
            }
        });
    });
    view! {
        <p class="muted">"Patients who asked for a day. Give each one a time."</p>
        <ErrorNote error=err/>
        <div class="panel"><div role="list">
            {move || match list.get() {
                None => super::settings::loading(),
                Some(l) if l.is_empty() => view! { <Empty title="No requests waiting" hint="Requests from WhatsApp booking appear here."/> }.into_any(),
                Some(l) => l.into_iter().map(|r| {
                    let rid = StoredValue::new(r.id.clone());
                    let start = StoredValue::new(Start {
                        patient: Some((r.patient_id.clone(), r.patient_name.clone(), r.mrn.clone())),
                        doctor: Some(format!("{}|{}", r.practitioner_id, r.clinic_id)),
                        date: Some(r.preferred_date.clone()),
                        request_id: Some(r.id.clone()),
                        ..Default::default()
                    });
                    view! {
                        <div class="li" role="listitem">
                            <span class="grow"><strong>{r.patient_name.clone()}</strong>" "<span class="mono muted small">{r.mrn.clone()}</span>
                                <div class="sub">{format!("{}, asked for {}, {}, {}", r.doctor_name, day_text(&r.preferred_date), part_text(&r.period), source_text(&r.source))}</div>
                                {r.answers.iter().map(|a| view! { <div class="sub">{format!("{} {}", a.question, a.answer)}</div> }).collect_view()}</span>
                            {can_change.get_untracked().then(|| view! {
                                <div class="row-end">
                                    <button class="btn small primary" on:click=move |_| on_book.run(start.get_value())>"Give a time"</button>
                                    <button class="btn small" on:click=move |_| spawn_local(async move {
                                        match act(format!("/booking-requests/{}/decline", rid.get_value()), json!({"reason": "The clinic could not fit the request"})).await { Ok(()) => reload.update(|n| *n += 1), Err(e) => err.set(Some(e)) }
                                    })>"Decline"</button>
                                </div>
                            })}
                        </div>
                    }
                }).collect_view().into_any(),
            }}
        </div></div>
    }
}
