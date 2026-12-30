//! My attendance (doc 13, mock-up docs/mockups/attendance.html): Check in and Check out inside the clinic's place, one's
//! own month, and asking for a correction. The place is read only when a button is pressed; the server decides.

use super::settings::{Sheet, get_str, loading, save, text_with};
use super::stock::get;
use crate::api::{self, Data};
use crate::app::{Ctx, Nav, Page};
use crate::util::{clock, iso_day, now_ms, today_iso};
use clinicflow_domain::attendance::{Review, Source, Status};
use clinicflow_domain::booking::weekday;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(super) struct SessionInfo {
    pub id: String,
    pub start: i64,
    pub end: Option<i64>,
    pub closed: bool,
    pub closed_by: Option<Source>,
    pub review: Option<Review>,
    pub overtime_min: i64,
    pub says: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(super) struct DayInfo {
    pub day: String,
    pub status: Status,
    pub late_min: i64,
    pub worked_min: i64,
    pub note: Option<String>,
    pub sessions: Vec<SessionInfo>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(super) struct Trail {
    pub at: i64,
    pub what: String,
    pub more: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(super) struct DayPage {
    pub name: String,
    pub shift: String,
    pub info: DayInfo,
    pub shift_ends: Vec<Option<i64>>,
    pub trail: Vec<Trail>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Open {
    pub id: String,
    pub start: i64,
    distance_m: Option<i64>,
    radius_m: Option<i64>,
    pub ended: bool,
    shift_end: Option<i64>,
    stay_until: Option<i64>,
    close_at: i64,
    says: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Mine {
    pub applies: bool,
    ready: bool,
    shift: String,
    /// They should be here now and have not checked in.
    pub due: bool,
    pub open: Option<Open>,
    last: Option<SessionInfo>,
    today_min: i64,
    half_days: i64,
    late_days: i64,
    days: Vec<DayInfo>,
    week: Vec<Ahead>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Ahead {
    day: String,
    what: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Answer {
    pub ok: bool,
    why: Option<String>,
    clinic: String,
    distance_m: i64,
    radius_m: i64,
    accuracy_m: i64,
}

/// Why nothing was sent, or what the server said.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    Refused(Answer),
    Blocked,
    /// No place was found in time.
    Missing,
    /// A page opened without https may not ask.
    Plain,
    Error(String),
}

impl Said {
    /// One line, for the small places.
    pub fn text(&self) -> String {
        match self {
            Said::Refused(a) if a.why.as_deref() == Some("weak") => {
                format!("Your location is not exact enough: your phone is only sure to within {} m. Go near a window and try again.", a.accuracy_m)
            }
            Said::Refused(a) => format!("You are {} m from {}, outside.", a.distance_m, a.clinic),
            Said::Blocked => "ClinicFlow cannot see your location. Allow it, then try again.".into(),
            Said::Missing => "Your phone did not find where you are. Turn on Location, go near a window and try again.".into(),
            Said::Plain => "Location does not work on this address. Use the ClinicFlow app, or your clinic's https address.".into(),
            Said::Error(e) => e.clone(),
        }
    }
}

pub(super) fn how_long(min: i64) -> String {
    match (min / 60, min % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// "Thu 24".
pub(super) fn short_day(iso: &str) -> String {
    const D: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let name = weekday(iso).and_then(|w| D.get(w as usize - 1)).copied().unwrap_or_default();
    format!("{name} {}", iso.get(8..10).unwrap_or_default().trim_start_matches('0'))
}

/// "December 2026" of "2026-12…".
pub(super) fn month_name(iso: &str) -> String {
    const M: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let m = iso.get(5..7).and_then(|m| m.parse::<usize>().ok()).and_then(|m| M.get(m.wrapping_sub(1))).copied().unwrap_or_default();
    format!("{m} {}", iso.get(..4).unwrap_or_default())
}

pub(super) struct Spot {
    pub lat: f64,
    pub lng: f64,
    pub accuracy: f64,
    pub age_s: i64,
}

/// Ask the phone where it is, now.
pub(super) async fn spot() -> Result<Spot, Said> {
    let Some(w) = web_sys::window() else { return Err(Said::Missing) };
    let safe = js_sys::Reflect::get(&w, &"isSecureContext".into()).ok().and_then(|v| v.as_bool()).unwrap_or(true);
    let geo = match w.navigator().geolocation() {
        Ok(g) if safe => g,
        _ => return Err(Said::Plain),
    };
    let opts = web_sys::PositionOptions::new();
    opts.set_enable_high_accuracy(true);
    opts.set_timeout(20_000);
    opts.set_maximum_age(0);
    let ask = js_sys::Promise::new(&mut |done, fail| {
        let found = Closure::once_into_js(move |p: JsValue| {
            let _ = done.call1(&JsValue::NULL, &p);
        });
        let lost = Closure::once_into_js(move |e: JsValue| {
            let _ = fail.call1(&JsValue::NULL, &e);
        });
        let _ = geo.get_current_position_with_error_callback_and_options(found.unchecked_ref(), Some(lost.unchecked_ref()), &opts);
    });
    match wasm_bindgen_futures::JsFuture::from(ask).await {
        Ok(p) => {
            let p: web_sys::Position = p.unchecked_into();
            let c = p.coords();
            let age_s = ((now_ms() as f64 - p.timestamp()) / 1000.0).max(0.0) as i64;
            Ok(Spot { lat: c.latitude(), lng: c.longitude(), accuracy: c.accuracy(), age_s })
        }
        Err(e) => {
            let code = js_sys::Reflect::get(&e, &"code".into()).ok().and_then(|c| c.as_f64());
            Err(if code == Some(1.0) { Said::Blocked } else { Said::Missing })
        }
    }
}

/// A name this browser keeps for itself, so a manager can see when someone uses a new phone.
fn device_name() -> String {
    const KEY: &str = "cf-phone";
    let Some(store) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) else { return String::new() };
    if let Ok(Some(d)) = store.get_item(KEY) {
        return d;
    }
    let d: String = (0..4).map(|_| format!("{:08x}", (js_sys::Math::random() * f64::from(u32::MAX)) as u32)).collect();
    let _ = store.set_item(KEY, &d);
    d
}

/// Check in ("in"), Check out ("out") or Still working ("stay").
pub async fn press(what: &str) -> Result<(), Said> {
    let s = spot().await?;
    let body = json!({"what": what, "lat": s.lat, "lng": s.lng, "accuracy": s.accuracy, "age_s": s.age_s, "device": device_name()});
    match api::post::<Data<Answer>>("/attendance/press", body).await {
        Ok(a) if a.data.ok => Ok(()),
        Ok(a) => Err(Said::Refused(a.data)),
        Err(e) => Err(Said::Error(e)),
    }
}

const TABLES: &[&str] = &["attendance_punches", "attendance_requests", "staff_shifts", "clinics", "leave_requests", "holidays", "roster_entries"];

/// One's own attendance now, kept up to date; for the shell.
pub fn watch(into: RwSignal<Option<Mine>>) {
    let load = move || {
        spawn_local(async move {
            if let Ok(d) = api::get::<Data<Mine>>("/attendance").await {
                into.set(Some(d.data));
            }
        })
    };
    load();
    crate::live::refresh(TABLES, 300, load);
}

/// Above the other pages, only when there is something to do.
#[component]
pub fn AttendanceStrip(mine: RwSignal<Option<Mine>>) -> impl IntoView {
    let nav = expect_context::<Nav>();
    let say = Memo::new(move |_| {
        mine.with(|m| {
            let m = m.as_ref()?;
            match &m.open {
                Some(o) if o.ended => Some((format!("Your shift has ended. Still at work? You are checked out at {}.", clock(o.close_at)), "Answer")),
                None if m.due => Some(("You have not checked in yet.".to_owned(), "Check in")),
                _ => None,
            }
        })
    });
    move || {
        say.get().filter(|_| nav.page.get() != Page::Attendance).map(|(text, go)| {
            view! {
                <div class="helping" role="status"><span>{text}</span>
                    <button class="btn small" on:click=move |_| nav.page.set(Page::Attendance)>{go}</button></div>
            }
        })
    }
}

/// How far from the clinic; the green part is inside.
fn reach(distance: i64, radius: i64, inside: bool) -> impl IntoView {
    let most = (radius * 8 / 5).max(distance * 5 / 4).max(1);
    let style = format!(
        "--edge-at:{:.1}%;--you:{:.1}%;--dot:var(--{})",
        radius as f64 / most as f64 * 100.0,
        distance as f64 / most as f64 * 100.0,
        if inside { "ok" } else { "bad" }
    );
    view! {
        <div class="reach" style=style>
            <b>{if inside { format!("Checked in {distance} m from the clinic, inside") } else { format!("{distance} m from the clinic, outside") }}</b>
            <div class="bar"></div>
            <div class="ends"><span>"Clinic"</span><span>{format!("The line is {radius} m, the furthest allowed")}</span></div>
        </div>
    }
}

/// `what`: "Check in", to be done again inside.
fn said_view(s: &Said, what: &str) -> AnyView {
    match s {
        Said::Refused(a) if a.why.as_deref() != Some("weak") => view! {
            {reach(a.distance_m, a.radius_m, false)}
            <div class="note bad">{format!("You are {} m from {}. {what} when you are inside.", a.distance_m, a.clinic)}</div>
        }
        .into_any(),
        Said::Refused(a) => view! {
            <div class="note warn"><b>"Your location is not exact enough."</b><br/>
                {format!("Your phone is only sure to within {} m. Go near a window and try again.", a.accuracy_m)}</div>
        }
        .into_any(),
        Said::Blocked => view! {
            <div class="note warn"><b>"ClinicFlow cannot see your location."</b><br/>
                {if api::in_phone_app() {
                    "Open the phone's Settings, then Apps, ClinicFlow, Permissions, Location, and choose \"While using the app\"."
                } else {
                    "Press the lock or settings mark beside the address, allow Location for this site, then try again."
                }}</div>
        }
        .into_any(),
        Said::Error(e) => view! { <div class="note bad">{e.clone()}</div> }.into_any(),
        other => view! { <div class="note warn">{other.text()}</div> }.into_any(),
    }
}

/// What happened on `day`, line by line; what came on another day says so.
pub(super) fn trail_view(lines: Vec<Trail>, day: &str) -> impl IntoView + use<> {
    let day = day.to_owned();
    view! {
        <ol class="trail">{lines.into_iter().map(|l| view! {
            <li><div><b class="num">{clock(l.at)}</b>{(iso_day(l.at) != day).then(|| view! { <div class="sub">{short_day(&iso_day(l.at))}</div> })}</div><div>{l.what}{l.more.map(|m| view! { <div class="sub">{m}</div> })}</div></li>
        }).collect_view()}</ol>
    }
}

/// "08:56 to 17:00, 18:10 to 20:00".
pub(super) fn times(sessions: &[SessionInfo]) -> String {
    let one = |s: &SessionInfo| match (s.end, s.closed) {
        (Some(e), _) => format!("{} to {}", clock(s.start), clock(e)),
        (None, true) => format!("from {}, end not known", clock(s.start)),
        (None, false) => format!("from {}", clock(s.start)),
    };
    sessions.iter().map(one).collect::<Vec<_>>().join(", ")
}

pub(super) fn status_badge(d: &DayInfo) -> Option<(&'static str, String)> {
    Some(match d.status {
        Status::In => ("ok", "At work".into()),
        Status::Review => ("bad", "To review".into()),
        Status::Present => ("ok", "Present".into()),
        Status::Late => ("warn", format!("Late {}", how_long(d.late_min))),
        Status::Half => ("info", "Half day".into()),
        Status::Absent => ("bad", "Absent".into()),
        Status::Leave => ("info", "Leave".into()),
        Status::Holiday => ("", "Holiday".into()),
        Status::Off if d.note.is_some() => ("", "Closed".into()),
        Status::Off => ("", "Weekly off".into()),
        Status::None => return None,
    })
}

/// To correct: the check-in and its day.
type Fixing = (String, String);

#[component]
pub fn Attendance() -> impl IntoView {
    let data = RwSignal::new(None::<Mine>);
    let error = RwSignal::new(None::<String>);
    let said = RwSignal::new(None::<Said>);
    let busy = RwSignal::new(false);
    let fixing = RwSignal::new(None::<Fixing>);
    let month = RwSignal::new(today_iso()[..7].to_owned());
    let now = RwSignal::new(now_ms());
    let load = move || get(format!("/attendance?month={}", month.get_untracked()), data, error);
    Effect::new(move |_| {
        month.track();
        load();
    });
    crate::live::refresh(TABLES, 120, load);
    let tick = set_interval_with_handle(move || now.set(now_ms()), std::time::Duration::from_secs(10)).ok();
    on_cleanup(move || {
        if let Some(t) = tick {
            t.clear();
        }
    });
    let go = move |what: &'static str| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        spawn_local(async move {
            let r = press(what).await;
            // The page may have been left while the phone looked for its place.
            if busy.try_get_untracked().is_none() {
                return;
            }
            said.set(r.err());
            busy.set(false);
            load();
        });
    };
    let button = move |class: &'static str, label: &'static str, what: &'static str| {
        view! { <button class=class disabled=move || busy.get() on:click=move |_| go(what)>{move || if busy.get() { "Finding where you are…" } else { label }}</button> }
    };
    let punch = move || {
        let Some(m) = data.get() else { return if error.get().is_some() { ().into_any() } else { loading() } };
        let head = move |under: String| view! { <div><div class="muted">{under}</div><div class="clock">{move || clock(now.get())}</div></div> };
        let refused = said.get();
        let away = matches!(&refused, Some(Said::Refused(a)) if a.why.as_deref() != Some("weak"));
        let sorry = refused.as_ref().map(|s| said_view(s, if m.open.is_some() { "Check out" } else { "Check in" }));
        if !m.applies {
            return view! { <Empty title="No attendance for you" hint="Your clinic does not ask you to check in."/> }.into_any();
        }
        let Some(o) = m.open else {
            if !m.ready {
                return view! { <Empty title="Not turned on yet" hint="Your clinic has not set the place for attendance."/> }.into_any();
            }
            return match m.last {
                Some(l) => view! {
                    {head("Checked out".into())}
                    {sorry.unwrap_or_else(|| view! {
                        <div class="note ok">{format!("{}. That is {} today.", times(std::slice::from_ref(&l)), how_long(m.today_min))}</div>
                    }.into_any())}
                    {button("btn second", "Check in again", "in")}
                }
                .into_any(),
                None => view! { {head(m.shift)}{sorry}{button("btn primary", "Check in", "in")} }.into_any(),
            };
        };
        let id = StoredValue::new((o.id.clone(), today_or(&m.days, &o.id)));
        let hope = sorry.is_none();
        view! {
            {head(format!("Checked in at {}", clock(o.start)))}
            {hope.then(|| view! {
                {(!o.ended).then(|| view! { <Badge tone="ok">{move || format!("At work, {}", how_long((now.get() - o.start).max(0) / 60_000))}</Badge> })}
                {(!o.ended).then(|| o.distance_m.zip(o.radius_m).map(|(d, r)| reach(d, r, d <= r)))}
                {o.stay_until.filter(|_| !o.ended).map(|_| view! {
                    <div class="note ok">{format!("You can work until {}. Your manager will approve the extra time.", clock(o.close_at))}</div>
                })}
                {o.ended.then(|| view! {
                    <div class="note warn"><b>{match o.stay_until.or(o.shift_end) {
                        Some(e) => format!("Your shift ended at {}. Still at work?", clock(e)),
                        None => "Still at work?".into(),
                    }}</b><br/>{format!("If you do nothing, you are checked out at {}.", clock(o.close_at))}</div>
                })}
            })}
            {sorry}
            {o.says.map(|s| view! { <div class="note ok">{format!("You told your manager you left at {}.", clock(s))}</div> })}
            {button("btn out", "Check out", "out")}
            {o.ended.then(|| button("btn second", "Still working", "stay"))}
            {(away && o.says.is_none()).then(|| view! {
                <button class="btn second" on:click=move |_| fixing.set(Some(id.get_value()))>"I left without checking out"</button>
            })}
        }
        .into_any()
    };
    let this_month = today_iso()[..7].to_owned();
    let latest = move || month.get() >= this_month;
    view! {
        <div class="page">
            <ErrorNote error=error/>
            <div class="att">
                <section class="panel punch" aria-live="polite">
                    {punch}
                    {move || data.with(|d| d.as_ref().is_some_and(|d| d.applies && d.ready)).then(|| view! {
                        <p class="muted small">"Your location is read only when you press the button."</p>
                    })}
                </section>
                <div class="panel">
                    <div class="section spread">
                        <MonthPick month=month latest=Signal::derive(latest)/>
                        <span class="muted small">{move || data.with(|d| d.as_ref().map(|d| format!("{} worked, {} late", days_text(d.half_days), d.late_days)))}</span>
                    </div>
                    <div class="list">{move || data.get().map(|d| {
                        let shown: Vec<DayInfo> = d.days.into_iter().filter(|d| d.status != Status::None || !d.sessions.is_empty()).collect();
                        if shown.is_empty() {
                            return view! { <Empty title="Nothing yet" hint="Your days show here after you check in."/> }.into_any();
                        }
                        shown.into_iter().map(|d| day_row(d, fixing)).collect_view().into_any()
                    })}</div>
                </div>
            </div>
            {move || data.with(|d| d.as_ref().filter(|d| d.applies).map(|d| d.week.iter().map(|a| (a.day.clone(), a.what.clone())).collect::<Vec<_>>())).map(super::salary::week_view)}
            <super::leave::MyLeave/>
            {move || fixing.get().map(|(id, day)| view! {
                <CorrectSheet session=id day=day on_close=Callback::new(move |sent: bool| { fixing.set(None); if sent { said.set(None); load(); } })/>
            })}
        </div>
    }
}

/// The day an open check-in belongs to: yesterday for a night.
fn today_or(days: &[DayInfo], session: &str) -> String {
    days.iter().find(|d| d.sessions.iter().any(|s| s.id == session)).map(|d| d.day.clone()).unwrap_or_else(today_iso)
}

pub(super) fn days_text(halves: i64) -> String {
    match (halves / 2, halves % 2) {
        (1, 0) => "1 day".into(),
        (n, 0) => format!("{n} days"),
        (n, _) => format!("{n}.5 days"),
    }
}

#[component]
pub(super) fn MonthPick(month: RwSignal<String>, latest: Signal<bool>) -> impl IntoView {
    let step = move |by: i64| {
        month.update(|m| {
            let (y, n) = (m.get(..4).and_then(|y| y.parse::<i64>().ok()).unwrap_or(2026), m.get(5..7).and_then(|n| n.parse::<i64>().ok()).unwrap_or(1));
            let all = y * 12 + n - 1 + by;
            *m = format!("{:04}-{:02}", all / 12, all % 12 + 1);
        })
    };
    view! {
        <div class="row">
            <button class="btn icon small" aria-label="Month before" on:click=move |_| step(-1)>"‹"</button>
            <strong>{move || month_name(&month.get())}</strong>
            <button class="btn icon small" aria-label="Next month" disabled=move || latest.get() on:click=move |_| step(1)>"›"</button>
        </div>
    }
}

fn day_row(d: DayInfo, fixing: RwSignal<Option<Fixing>>) -> impl IntoView {
    let forgot = d.sessions.iter().find(|s| s.closed_by == Some(Source::System));
    let mut sub = d.note.clone().unwrap_or_else(|| times(&d.sessions));
    if let Some(s) = forgot {
        sub.push_str(", closed by the system");
        if let Some(t) = s.says {
            sub.push_str(&format!(". You said {}", clock(t)));
        }
    }
    let fix = forgot.filter(|s| s.says.is_none()).map(|s| (s.id.clone(), d.day.clone()));
    view! {
        <div class="li">
            <div class="grow"><strong>{short_day(&d.day)}</strong>{(!sub.is_empty()).then(|| view! { <div class="sub">{sub}</div> })}</div>
            {status_badge(&d).map(|(tone, label)| view! { <Badge tone=tone>{label}</Badge> })}
            {fix.map(|f| view! { <button class="btn small" on:click=move |_| fixing.set(Some(f.clone()))>"Correct it"</button> })}
        </div>
    }
}

#[component]
fn CorrectSheet(session: String, day: String, on_close: Callback<bool>) -> impl IntoView {
    let id = StoredValue::new(session);
    let form = RwSignal::new(json!({"left_at": "", "reason": ""}));
    let (busy, error) = (RwSignal::new(false), RwSignal::new(None::<String>));
    let page = RwSignal::new(None::<DayPage>);
    get(format!("/attendance/days/{day}"), page, error);
    view! {
        <Sheet title=format!("Correct {}", short_day(&day)) on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <div>{move || page.get().map(|p| trail_view(p.trail, &p.info.day))}</div>
                <div>
                    {text_with("When did you leave?", form, "left_at", "time", "", Signal::derive(|| false))}
                    {text_with("What happened?", form, "reason", "text", "For example: stayed for a late dressing, forgot to check out.", Signal::derive(|| false))}
                    <ErrorNote error=error/>
                </div>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() || get_str(form, "left_at").is_empty() || get_str(form, "reason").trim().is_empty() on:click=move |_| {
                    let mut body = form.get_untracked();
                    body["session"] = json!(id.get_value());
                    save("/attendance/correction".into(), body, busy, error, move |_: Value| on_close.run(true));
                }>"Send to manager"</button>
            </div>
        </Sheet>
    }
}

/// Signing out while checked in: ask, since the two are not the same.
#[component]
pub fn SignOutSheet(since: i64, sign_out: Callback<()>, on_close: Callback<()>) -> impl IntoView {
    let busy = RwSignal::new(false);
    let said = RwSignal::new(None::<Said>);
    let ctx = expect_context::<Ctx>();
    view! {
        <Sheet title="Check out too?" on_close=on_close>
            <div class="sheet-body"><div>
                <p>{format!("You are checked in since {}. Signing out does not check you out.", clock(since))}</p>
                {move || said.get().map(|s| said_view(&s, "Check out"))}
            </div></div>
            <div class="sheet-foot">
                <button class="btn" disabled=move || busy.get() on:click=move |_| sign_out.run(())>"Only sign out"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                    busy.set(true);
                    spawn_local(async move {
                        let r = press("out").await;
                        if busy.try_get_untracked().is_none() {
                            return;
                        }
                        busy.set(false);
                        match r {
                            Ok(()) => sign_out.run(()),
                            Err(Said::Error(e)) if e == api::SIGNED_OUT => ctx.check(&e),
                            Err(s) => said.set(Some(s)),
                        }
                    });
                }>{move || if busy.get() { "Finding where you are…" } else { "Check out and sign out" }}</button>
            </div>
        </Sheet>
    }
}
