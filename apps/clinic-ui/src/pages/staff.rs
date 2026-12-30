//! Staff › attendance for the manager (doc 13, mock-up docs/mockups/attendance.html): who is in now and what waits for a
//! decision, one day in full, the month, and shifts.

use super::attendance::{DayInfo, DayPage, MonthPick, days_text, how_long, month_name, short_day, status_badge, times, trail_view};
use super::reports::download;
use super::settings::{Sheet, get_str, loading, opts, save, select, text, text_with, tick};
use super::stock::get;
use crate::api;
use crate::util::{clock, today_iso};
use clinicflow_domain::attendance::{Part, Review, Status};
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Icon, initials};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};
use wasm_bindgen::JsCast;

const TABLES: &[&str] = &["attendance_punches", "attendance_requests", "staff_shifts", "shifts", "leave_requests", "holidays", "roster_entries"];
const DAY_MS: i64 = 86_400_000;
/// India is 5 h 30 min ahead.
const AHEAD_MS: i64 = 19_800_000;

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct ToReview {
    session: String,
    user_id: String,
    name: String,
    day: String,
    why: Option<Review>,
    end: Option<i64>,
    says: Option<i64>,
    reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct PersonToday {
    id: String,
    name: String,
    role: String,
    clinic: String,
    state: String,
    start: Option<i64>,
    end: Option<i64>,
    late_min: i64,
    session: Option<String>,
    note: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Board {
    day: String,
    review: Vec<ToReview>,
    people: Vec<PersonToday>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct MonthRow {
    id: String,
    name: String,
    role: String,
    half_days: i64,
    leave_halves: i64,
    late_days: i64,
    worked_min: i64,
    overtime_min: i64,
    forgot: i64,
    days: Vec<DayInfo>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct ShiftInfo {
    id: String,
    name: String,
    parts: Vec<Part>,
    people: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct StaffShift {
    id: String,
    name: String,
    role: String,
    shift_id: Option<String>,
    off_days: String,
    checks_in: bool,
    has_pin: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct ShiftBoard {
    shifts: Vec<ShiftInfo>,
    people: Vec<StaffShift>,
}

/// Whose day is open, and which check-in when it is known.
#[derive(Clone, Debug, PartialEq)]
struct Look {
    user: String,
    day: String,
    session: Option<String>,
}

#[component]
pub fn Staff() -> impl IntoView {
    let can = |p: &str| expect_context::<crate::app::Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.can(p)));
    let salary = can("hrm.payroll");
    let tabs: Vec<(&'static str, &'static str)> = [
        ("today", "Today", "hrm.attendance"),
        ("month", "Month", "hrm.attendance"),
        ("leave", "Leave", "hrm.leave"),
        ("roster", "Roster", "hrm.attendance"),
        ("shifts", "Shifts", "hrm.attendance"),
        ("records", "Records", "hrm.staff"),
        ("salary", "Salary", "hrm.payroll"),
    ]
    .into_iter()
    .filter(|t| can(t.2))
    .map(|t| (t.0, t.1))
    .collect();
    let tab = RwSignal::new(tabs.first().map(|t| t.0).unwrap_or("today"));
    view! {
        <div class="page">
            <div class="tabs" role="radiogroup" aria-label="Show">
                {tabs.into_iter().map(|(k, label)| view! {
                    <button class="tab" role="radio" aria-checked=move || (tab.get() == k).to_string() class:on=move || tab.get() == k on:click=move |_| tab.set(k)>{label}</button>
                }).collect_view()}
            </div>
            {move || match tab.get() {
                "month" => view! { <Month/> }.into_any(),
                "shifts" => view! { <Shifts/> }.into_any(),
                "leave" => view! { <super::leave::LeaveTab/> }.into_any(),
                "roster" => view! { <super::leave::RosterTab/> }.into_any(),
                "records" => view! { <super::salary::RecordsTab see_bank=salary/> }.into_any(),
                "salary" => view! { <super::salary::SalaryTab/> }.into_any(),
                _ => view! { <Today/> }.into_any(),
            }}
        </div>
    }
}

// ---------------------------------------------------------------- Today

#[component]
fn Today() -> impl IntoView {
    let data = RwSignal::new(None::<Board>);
    let error = RwSignal::new(None::<String>);
    let look = RwSignal::new(None::<Look>);
    let adding = RwSignal::new(None::<(String, String)>);
    let leaving = RwSignal::new(None::<(String, String)>);
    let load = move || get("/staff-attendance/today".into(), data, error);
    load();
    crate::live::refresh(TABLES, 120, load);
    view! {
        <ErrorNote error=error/>
        {move || {
            let Some(b) = data.get() else { return if error.get().is_some() { ().into_any() } else { view! { <div class="panel">{loading()}</div> }.into_any() } };
            let count = |f: &dyn Fn(&PersonToday) -> bool| b.people.iter().filter(|p| f(p)).count();
            let tally = [
                ("In now", count(&|p| p.state == "in")),
                ("Late today", count(&|p| p.late_min > 0)),
                ("Not come", count(&|p| p.state == "absent")),
                ("Gone home", count(&|p| p.state == "gone")),
                ("On leave", count(&|p| p.state == "leave")),
                ("Off", count(&|p| p.state == "off" || p.state == "holiday")),
            ];
            let mut clinics: Vec<&str> = b.people.iter().map(|p| p.clinic.as_str()).collect();
            clinics.sort_unstable();
            clinics.dedup();
            let several = clinics.len() > 1;
            let (review, day, all) = (b.review.clone(), b.day.clone(), b.people.len());
            view! {
                <div class="panel section"><dl class="tally">{tally.into_iter().map(|(t, n)| view! { <div><dt>{t}</dt><dd>{n}</dd></div> }).collect_view()}</dl></div>
                {(!review.is_empty()).then(|| view! {
                    <div class="panel"><div class="list-head">{format!("To review ({})", review.len())}</div><div class="list">
                        {review.into_iter().map(|r| review_row(r, look)).collect_view()}
                    </div></div>
                })}
                <div class="panel"><div class="list-head">{format!("Everyone ({all})")}</div><div class="list">
                    {if all == 0 { view! { <Empty title="Nobody yet" hint="Staff show here once they are added in Settings and their clinic is chosen."/> }.into_any() } else {
                        b.people.into_iter().map(|p| person_row(p, several, &day, look, adding, leaving)).collect_view().into_any()
                    }}
                </div></div>
            }.into_any()
        }}
        {move || look.get().map(|l| view! { <DaySheet look=l on_close=Callback::new(move |changed: bool| { look.set(None); if changed { load(); } }) add=adding/> })}
        {move || adding.get().map(|(id, name)| view! { <AddSheet user=id name=name day=today_iso() on_close=Callback::new(move |changed: bool| { adding.set(None); if changed { load(); } })/> })}
        {move || leaving.get().map(|(id, name)| view! { <OutSheet session=id name=name on_close=Callback::new(move |changed: bool| { leaving.set(None); if changed { load(); } })/> })}
    }
}

fn review_row(r: ToReview, look: RwSignal<Option<Look>>) -> impl IntoView {
    let what = match (r.why, r.end) {
        (Some(Review::Forgot), Some(e)) => format!("closed by the system at {}", clock(e)),
        (Some(Review::Forgot), None) => "closed by the system, end not known".into(),
        (Some(Review::Overtime), Some(e)) => format!("worked on until {}", clock(e)),
        (Some(Review::Twice), _) => "checked out on two devices".into(),
        _ => "asks for a correction".into(),
    };
    let says = match (r.says, &r.reason, r.why) {
        (Some(t), Some(why), _) => format!(". Says {}, \"{why}\"", clock(t)),
        (_, _, Some(Review::Forgot)) => ". No answer yet".into(),
        _ => String::new(),
    };
    let to = Look { user: r.user_id, day: r.day.clone(), session: Some(r.session) };
    view! {
        <div class="li"><span class="avatar">{initials(&r.name)}</span>
            <div class="grow"><strong>{r.name}</strong><div class="sub">{format!("{}: {what}{says}", short_day(&r.day))}</div></div>
            <button class="btn small primary" on:click=move |_| look.set(Some(to.clone()))>"Review"</button></div>
    }
}

fn person_row(
    p: PersonToday,
    several: bool,
    day: &str,
    look: RwSignal<Option<Look>>,
    adding: RwSignal<Option<(String, String)>>,
    leaving: RwSignal<Option<(String, String)>>,
) -> impl IntoView {
    let when = match (p.start, p.end) {
        (Some(a), Some(b)) => format!("{} to {}", clock(a), clock(b)),
        (Some(a), None) => format!("from {}", clock(a)),
        _ => String::new(),
    };
    let late = p.late_min > 0;
    let (tone, label) = match p.state.as_str() {
        "in" if late => ("warn", format!("Late {}", how_long(p.late_min))),
        "in" => ("ok", "In now".to_owned()),
        "gone" => ("", "Gone home".into()),
        "absent" => ("bad", "Not come".into()),
        "off" => ("", p.note.clone().map(|_| "Clinic closed".to_owned()).unwrap_or_else(|| "Weekly off".into())),
        "leave" => ("info", p.note.clone().unwrap_or_else(|| "On leave".into())),
        "holiday" => ("", p.note.clone().unwrap_or_else(|| "Holiday".into())),
        "later" => ("", "Not yet".into()),
        _ => ("", "Not in".into()),
    };
    let sub = if several { format!("{}, {}", p.role, p.clinic) } else { p.role.clone() };
    let who = StoredValue::new((p.id.clone(), p.name.clone()));
    let to = Look { user: p.id.clone(), day: day.to_owned(), session: None };
    let act = match (p.session.clone(), p.state.as_str()) {
        (Some(s), "in") => {
            let v = (s, p.name.clone());
            view! { <button class="btn small" on:click=move |_| leaving.set(Some(v.clone()))>"Check out now"</button> }.into_any()
        }
        (_, "absent" | "later" | "none") => {
            view! { <button class="btn small" on:click=move |_| adding.set(Some(who.get_value()))>"Add time"</button> }.into_any()
        }
        _ => ().into_any(),
    };
    view! {
        <div class="li who-row"><span class="avatar">{initials(&p.name)}</span>
            <button class="grow plain" on:click=move |_| look.set(Some(to.clone()))><strong>{p.name}</strong><div class="sub">{sub}</div></button>
            <span class="t">{when}</span><Badge tone=tone>{label}</Badge>{act}</div>
    }
}

#[component]
fn OutSheet(session: String, name: String, on_close: Callback<bool>) -> impl IntoView {
    let id = StoredValue::new(session);
    let form = RwSignal::new(json!({"reason": ""}));
    let (busy, error) = (RwSignal::new(false), RwSignal::new(None::<String>));
    view! {
        <Sheet title=format!("Check out {name}") on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body"><div>
                <p>"They are checked out as of now, and told about it."</p>
                {text_with("Why?", form, "reason", "text", "For example: phone is dead.", Signal::derive(|| false))}
                <ErrorNote error=error/>
            </div></div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() || get_str(form, "reason").trim().is_empty() on:click=move |_| {
                    save(format!("/staff-attendance/sessions/{}/check-out", id.get_value()), form.get_untracked(), busy, error, move |_: Value| on_close.run(true));
                }>"Check out now"</button>
            </div>
        </Sheet>
    }
}

#[component]
fn AddSheet(user: String, name: String, day: String, on_close: Callback<bool>) -> impl IntoView {
    let form = RwSignal::new(json!({"user_id": user, "day": day, "came": "", "left": "", "note": ""}));
    let (busy, error) = (RwSignal::new(false), RwSignal::new(None::<String>));
    let plain = Signal::derive(|| false);
    view! {
        <Sheet title=format!("Add time for {name}") on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body"><div>
                {text_with("Day", form, "day", "date", "", plain)}
                <div class="set-two">
                    {text_with("Came at", form, "came", "time", "", plain)}
                    {text_with("Left at", form, "left", "time", "Empty: still at work.", plain)}
                </div>
                {text_with("Note", form, "note", "text", "Why there was no check in. It stays with the record.", plain)}
                <ErrorNote error=error/>
            </div></div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() || get_str(form, "came").is_empty() || get_str(form, "note").trim().is_empty() on:click=move |_| {
                    save("/staff-attendance/add".into(), form.get_untracked(), busy, error, move |_: Value| on_close.run(true));
                }>"Add time"</button>
            </div>
        </Sheet>
    }
}

// ---------------------------------------------------------------- one day

/// "18:20" on the day someone came, or the next morning.
fn at_time(start: i64, t: &str) -> Option<i64> {
    let (h, m) = t.split_once(':')?;
    let min: i64 = h.parse::<i64>().ok()? * 60 + m.get(..2)?.parse::<i64>().ok()?;
    let at = start - (start + AHEAD_MS).rem_euclid(DAY_MS) + min * 60_000;
    Some(if at <= start { at + DAY_MS } else { at })
}

#[component]
fn DaySheet(look: Look, on_close: Callback<bool>, add: RwSignal<Option<(String, String)>>) -> impl IntoView {
    let page = RwSignal::new(None::<DayPage>);
    let error = RwSignal::new(None::<String>);
    get(format!("/staff-attendance/people/{}/days/{}", look.user, look.day), page, error);
    let (user, wanted) = (StoredValue::new(look.user.clone()), StoredValue::new(look.session.clone()));
    let picked = RwSignal::new(None::<String>);
    let title = short_day(&look.day);
    view! {
        <Sheet title=title on_close=Callback::new(move |_| on_close.run(false))>
            {move || {
                let Some(p) = page.get() else {
                    return view! { <div class="sheet-body"><div>{move || if error.get().is_some() { view! { <ErrorNote error=error/> }.into_any() } else { loading() }}</div></div> }.into_any();
                };
                let s = &p.info.sessions;
                let id = picked.get().or(wanted.get_value()).or_else(|| s.iter().find(|s| s.review.is_some() || s.says.is_some()).or(s.last()).map(|s| s.id.clone()));
                let at = s.iter().position(|s| Some(&s.id) == id.as_ref());
                let several = s.len() > 1;
                let name = p.name.clone();
                view! {
                    <div class="sheet-body">
                        <div><strong>{p.name.clone()}</strong><span class="muted small">{p.shift.clone()}</span>
                            {status_badge(&p.info).map(|(tone, label)| view! { <div><Badge tone=tone>{label}</Badge></div> })}</div>
                        <div>{if p.trail.is_empty() { view! { <p class="muted">{p.info.note.clone().unwrap_or_else(|| "No check in on this day.".into())}</p> }.into_any() } else { trail_view(p.trail.clone(), &p.info.day).into_any() }}</div>
                        {several.then(|| view! {
                            <div><span class="label">"Which time?"</span><div class="opts" role="radiogroup" aria-label="Which time">{s.iter().map(|x| {
                                let (id2, on) = (x.id.clone(), Some(&x.id) == id.as_ref());
                                view! { <label class="opt"><input type="radio" name="which" prop:checked=on on:change=move |_| picked.set(Some(id2.clone()))/><span class="grow">{times(std::slice::from_ref(x))}</span></label> }
                            }).collect_view()}</div></div>
                        })}
                    </div>
                    {match at {
                        Some(i) => view! { <DecideForm page=p.clone() at=i on_done=Callback::new(move |_| on_close.run(true))/> }.into_any(),
                        None if p.info.sessions.is_empty() => {
                            view! { <div class="sheet-foot"><button class="btn" on:click=move |_| {
                                let who = (user.get_value(), name.clone());
                                on_close.run(false);
                                add.set(Some(who));
                            }>"Add time"</button></div> }.into_any()
                        }
                        None => ().into_any(),
                    }}
                }.into_any()
            }}
        </Sheet>
    }
}

/// When did they leave: what they say, what is written, or another time.
#[component]
fn DecideForm(page: DayPage, at: usize, on_done: Callback<()>) -> impl IntoView {
    let s = page.info.sessions[at].clone();
    let shift_end = page.shift_ends.get(at).copied().flatten();
    let first = if s.says.is_some() {
        "says"
    } else if s.end.is_some() {
        "end"
    } else {
        "other"
    };
    let choice = RwSignal::new(first);
    let other = RwSignal::new(String::new());
    let form = RwSignal::new(json!({"note": "", "overtime": s.overtime_min > 0}));
    let (busy, error) = (RwSignal::new(false), RwSignal::new(None::<String>));
    let (start, end, says) = (s.start, s.end, s.says);
    let left = Memo::new(move |_| match choice.get() {
        "says" => says,
        "end" => end,
        _ => at_time(start, &other.get()),
    });
    let changes = Memo::new(move |_| end.is_some() && left.get().map(clock) != end.map(clock));
    let extra = Memo::new(move |_| left.get().zip(shift_end).map(|(l, e)| (l - e) / 60_000).filter(|m| *m > 0));
    let written = if end.is_some() && end.map(clock) == shift_end.map(clock) { "Shift end" } else { "As it is written" };
    let radio = move |key: &'static str, label: &'static str, t: Option<i64>| {
        t.map(|t| view! {
            <label class="opt"><input type="radio" name="left" prop:checked=move || choice.get() == key on:change=move |_| choice.set(key)/><span class="grow">{label}</span><b class="num">{clock(t)}</b></label>
        })
    };
    let path = format!("/staff-attendance/sessions/{}/decide", s.id);
    let path = StoredValue::new(path);
    view! {
        <div class="sheet-body decide">
            <div><span class="label">"Left at"</span>
                <div class="opts" role="radiogroup" aria-label="Left at">
                    {radio("says", "What they say", says)}
                    {radio("end", written, end)}
                    <label class="opt"><input type="radio" name="left" prop:checked=move || choice.get() == "other" on:change=move |_| choice.set("other")/><span class="grow">"Another time"</span>
                        <input class="input" type="time" aria-label="Another time" prop:value=move || other.get() on:input=move |ev| { choice.set("other"); other.set(event_target_value(&ev)); }/></label>
                </div>
                {move || extra.get().map(|m| view! {
                    <label class="check"><input type="checkbox" prop:checked=move || form.with(|f| f["overtime"].as_bool().unwrap_or(false))
                        on:change=move |ev| form.update(|f| f["overtime"] = json!(event_target_checked(&ev)))/>{format!("Count {} as overtime", how_long(m))}</label>
                })}
            </div>
            <div>{text("Note (needed when the time changes)", form, "note")}<ErrorNote error=error/></div>
        </div>
        <div class="sheet-foot">
            <button class="btn primary" disabled=move || busy.get() || left.get().is_none() || (changes.get() && get_str(form, "note").trim().is_empty()) on:click=move |_| {
                let Some(l) = left.get_untracked() else { return };
                let mut body = form.get_untracked();
                body["left_at"] = json!(clock(l));
                save(path.get_value(), body, busy, error, move |_: Value| on_done.run(()));
            }>"Save"</button>
        </div>
    }
}

// ---------------------------------------------------------------- Month

fn mark(s: Status) -> (&'static str, &'static str, &'static str) {
    match s {
        Status::In => ("P", "✓", "At work"),
        Status::Present => ("P", "✓", "Present"),
        Status::Late => ("L", "L", "Late"),
        Status::Half => ("H", "½", "Half day"),
        Status::Absent => ("A", "A", "Absent"),
        Status::Leave => ("V", "V", "Leave"),
        Status::Holiday => ("V", "F", "Holiday"),
        Status::Off => ("O", "–", "Off"),
        Status::Review => ("R", "!", "To review"),
        Status::None => ("", "", ""),
    }
}

/// A cell for Excel. A name that begins like a formula is kept as text.
fn cell(s: &str) -> String {
    let safe = if s.starts_with(['=', '+', '-', '@']) { format!("'{s}") } else { s.to_owned() };
    format!("\"{}\"", safe.replace('"', "\"\""))
}

fn csv(rows: &[MonthRow]) -> String {
    let hours = |m: i64| format!("{:.2}", m as f64 / 60.0);
    let days: Vec<String> = rows.first().map(|r| r.days.iter().map(|d| d.day.clone()).collect()).unwrap_or_default();
    let mut out = String::from("Name,Role,Days worked,Leave days,Late days,Hours,Overtime hours,Forgot to check out");
    for d in &days {
        out.push_str(&format!(",{d}"));
    }
    for r in rows {
        out.push_str(&format!(
            "\r\n{},{},{},{},{},{},{},{}",
            cell(&r.name),
            cell(&r.role),
            r.half_days as f64 / 2.0,
            r.leave_halves as f64 / 2.0,
            r.late_days,
            hours(r.worked_min),
            hours(r.overtime_min),
            r.forgot
        ));
        for d in &r.days {
            let t = times(&d.sessions);
            let word = mark(d.status).2;
            out.push(',');
            out.push_str(&cell(&if t.is_empty() { word.to_owned() } else { format!("{word} {t}") }));
        }
    }
    out
}

#[component]
fn Month() -> impl IntoView {
    let this = today_iso()[..7].to_owned();
    let month = RwSignal::new(this.clone());
    let data = RwSignal::new(None::<Vec<MonthRow>>);
    let error = RwSignal::new(None::<String>);
    let look = RwSignal::new(None::<Look>);
    let adding = RwSignal::new(None::<(String, String)>);
    let wrap = NodeRef::<leptos::html::Div>::new();
    let load = move || get(format!("/staff-attendance/month?month={}", month.get_untracked()), data, error);
    Effect::new(move |_| {
        month.track();
        data.set(None);
        load();
    });
    crate::live::refresh(TABLES, 300, load);
    // On a small screen the latest days are what matters.
    Effect::new(move |_| {
        if data.with(Option::is_some) {
            request_animation_frame(move || {
                let Some(w) = wrap.get_untracked() else { return };
                let last = w.query_selector("th.last").ok().flatten().and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok());
                if let Some(l) = last {
                    w.set_scroll_left((l.offset_left() + l.offset_width() - w.client_width()).max(0));
                }
            });
        }
    });
    let look_day = StoredValue::new(String::new());
    view! {
        <div class="toolbar">
            <MonthPick month=month latest=Signal::derive(move || month.get() >= this)/>
            <button class="btn" disabled=move || data.with(|d| d.as_ref().is_none_or(Vec::is_empty)) on:click=move |_| {
                if let Some(rows) = data.get_untracked() {
                    download(&format!("attendance_{}.csv", month.get_untracked()), &csv(&rows));
                }
            }>"Excel"</button>
        </div>
        <ErrorNote error=error/>
        {move || {
            let Some(rows) = data.get() else { return if error.get().is_some() { ().into_any() } else { view! { <div class="panel">{loading()}</div> }.into_any() } };
            if rows.is_empty() {
                return view! { <div class="panel"><Empty title="Nobody in this month"/></div> }.into_any();
            }
            let days: Vec<String> = rows[0].days.iter().map(|d| d.day.clone()).collect();
            let n = days.len();
            let name = month_name(&month.get_untracked());
            view! {
                <div class="panel table-wrap" node_ref=wrap tabindex="0" role="region" aria-label=format!("{name} attendance")><table class="month">
                    <thead><tr><th class="n" scope="col">"Name"</th><th class="s" scope="col">"Worked"</th><th class="s" scope="col">"Late"</th>
                        {days.iter().enumerate().map(|(i, d)| {
                            let t = short_day(d);
                            view! { <th scope="col" class:last=i + 1 == n>{t[..1].to_owned()}<br/>{t[4..].to_owned()}</th> }
                        }).collect_view()}</tr></thead>
                    <tbody>{rows.into_iter().map(|r| {
                        let user = r.id.clone();
                        let who = r.name.clone();
                        let worked = days_text(r.half_days).trim_end_matches("days").trim_end_matches("day").trim().to_owned();
                        view! { <tr><th class="n" scope="row">{r.name}</th><td class="s">{worked}</td><td class="s">{(r.late_days > 0).then_some(r.late_days)}</td>
                            {r.days.into_iter().map(|d| {
                                let (class, sign, word) = mark(d.status);
                                if sign.is_empty() { return view! { <td></td> }.into_any(); }
                                let to = Look { user: user.clone(), day: d.day.clone(), session: None };
                                view! { <td><button class=format!("mday {class}") aria-label=format!("{who}, {}: {word}", short_day(&d.day)) on:click=move |_| { look_day.set_value(to.day.clone()); look.set(Some(to.clone())) }>{sign}</button></td> }.into_any()
                            }).collect_view()}</tr> }
                    }).collect_view()}</tbody>
                </table></div>
                <div class="month-key">{[Status::Present, Status::Late, Status::Half, Status::Absent, Status::Leave, Status::Holiday, Status::Off, Status::Review].into_iter().map(|s| {
                    let (class, sign, word) = mark(s);
                    view! { <span><i class=format!("mday {class}")>{sign}</i>{word}</span> }
                }).collect_view()}</div>
            }.into_any()
        }}
        {move || look.get().map(|l| view! { <DaySheet look=l on_close=Callback::new(move |changed: bool| { look.set(None); if changed { load(); } }) add=adding/> })}
        {move || adding.get().map(|(id, name)| view! { <AddSheet user=id name=name day=look_day.get_value() on_close=Callback::new(move |changed: bool| { adding.set(None); if changed { load(); } })/> })}
    }
}

// ---------------------------------------------------------------- Shifts

const WEEK: [(&str, &str); 7] = [("1", "Mon"), ("2", "Tue"), ("3", "Wed"), ("4", "Thu"), ("5", "Fri"), ("6", "Sat"), ("7", "Sun")];

fn hhmm(min: i64) -> String {
    format!("{:02}:{:02}", min / 60, min % 60)
}

fn part_text(p: &Part) -> String {
    format!("{} to {}{}", hhmm(p.start), hhmm(p.end), if p.end <= p.start { " the next day" } else { "" })
}

fn off_text(off: &str) -> String {
    let names: Vec<&str> = WEEK.iter().filter(|(k, _)| off.split(',').any(|d| d == *k)).map(|(_, n)| *n).collect();
    if names.is_empty() { "no weekly off".into() } else { format!("off on {}", names.join(" and ")) }
}

#[component]
fn Shifts() -> impl IntoView {
    let data = RwSignal::new(None::<ShiftBoard>);
    let error = RwSignal::new(None::<String>);
    let shift = RwSignal::new(None::<Option<ShiftInfo>>);
    let person = RwSignal::new(None::<StaffShift>);
    let load = move || get("/staff-attendance/shifts".into(), data, error);
    load();
    crate::live::refresh(TABLES, 300, load);
    view! {
        <ErrorNote error=error/>
        {move || {
            let Some(b) = data.get() else { return if error.get().is_some() { ().into_any() } else { view! { <div class="panel">{loading()}</div> }.into_any() } };
            let names: Vec<(String, String)> = b.shifts.iter().map(|s| (s.id.clone(), s.name.clone())).collect();
            view! {
                <div class="set-two shifts">
                    <div class="panel">
                        <div class="section spread"><span class="section-title">"Shifts"</span>
                            <button class="btn small" on:click=move |_| shift.set(Some(None))><Icon name="plus"/>"New shift"</button></div>
                        {if b.shifts.is_empty() { view! { <Empty title="No shifts yet" hint="Without a shift, hours are counted but nobody is late or absent."/> }.into_any() } else { view! {
                            <div class="list">{b.shifts.into_iter().map(|s| {
                                let v = s.clone();
                                let sub = s.parts.iter().map(part_text).collect::<Vec<_>>().join(", ");
                                view! { <button class="li" on:click=move |_| shift.set(Some(Some(v.clone())))><span class="grow"><strong>{s.name}</strong><div class="sub">{sub}</div></span>
                                    <span class="muted">{if s.people == 1 { "1 person".to_owned() } else { format!("{} people", s.people) }}</span></button> }
                            }).collect_view()}</div>
                        }.into_any() }}
                    </div>
                    <div class="panel">
                        <div class="section"><span class="section-title">"Who works when"</span></div>
                        <div class="list">{b.people.into_iter().map(|p| {
                            let v = p.clone();
                            let on = p.shift_id.as_ref().and_then(|id| names.iter().find(|n| n.0 == *id)).map(|n| n.1.clone());
                            let sub = if !p.checks_in { "does not check in".into() } else { off_text(&p.off_days) };
                            view! { <button class="li" on:click=move |_| person.set(Some(v.clone()))><span class="grow"><strong>{p.name}</strong><div class="sub">{format!("{}, {sub}", p.role)}</div></span>
                                {match on { Some(n) => view! { <span>{n}</span> }.into_any(), None => view! { <span class="muted">"No shift"</span> }.into_any() }}</button> }
                        }).collect_view()}</div>
                    </div>
                </div>
            }.into_any()
        }}
        {move || shift.get().map(|s| view! { <ShiftSheet shift=s on_close=Callback::new(move |changed: bool| { shift.set(None); if changed { load(); } })/> })}
        {move || person.get().map(|p| {
            let all = data.with_untracked(|d| d.as_ref().map(|d| d.shifts.clone()).unwrap_or_default());
            view! { <PersonSheet person=p shifts=all on_close=Callback::new(move |changed: bool| { person.set(None); if changed { load(); } })/> }
        })}
    }
}

#[component]
fn ShiftSheet(shift: Option<ShiftInfo>, on_close: Callback<bool>) -> impl IntoView {
    let id = StoredValue::new(shift.as_ref().map(|s| s.id.clone()).unwrap_or_default());
    let is_new = shift.is_none();
    let part = |i: usize| shift.as_ref().and_then(|s| s.parts.get(i)).map(|p| (hhmm(p.start), hhmm(p.end))).unwrap_or_default();
    let ((a, b), (c, d)) = (part(0), part(1));
    let form = RwSignal::new(json!({"name": shift.as_ref().map(|s| s.name.clone()).unwrap_or_default(), "a": a, "b": b, "two": !c.is_empty(), "c": c, "d": d}));
    let (busy, error) = (RwSignal::new(false), RwSignal::new(None::<String>));
    let plain = Signal::derive(|| false);
    let two = Memo::new(move |_| form.with(|f| f["two"].as_bool().unwrap_or(false)));
    let minutes = move |k: &str| get_str(form, k).split_once(':').and_then(|(h, m)| Some(h.parse::<i64>().ok()? * 60 + m.get(..2)?.parse::<i64>().ok()?));
    let submit = move |_| {
        let mut parts = vec![(minutes("a"), minutes("b"))];
        if two.get_untracked() {
            parts.push((minutes("c"), minutes("d")));
        }
        let Some(parts) = parts.into_iter().map(|(s, e)| Some(json!({"start": s?, "end": e?}))).collect::<Option<Vec<Value>>>() else {
            error.set(Some("Fill in the times".into()));
            return;
        };
        let body = json!({"id": id.get_value(), "name": get_str(form, "name"), "parts": parts});
        save("/staff-attendance/shifts".into(), body, busy, error, move |_: Value| on_close.run(true));
    };
    view! {
        <Sheet title=if is_new { "New shift" } else { "Change shift" } on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body"><div>
                {text("Name", form, "name")}
                <div class="set-two">{text_with("From", form, "a", "time", "", plain)}{text_with("To", form, "b", "time", "", plain)}</div>
                {tick("Two parts, with a long break between", form, "two")}
                {move || two.get().then(|| view! {
                    <div class="set-two">{text_with("Second part from", form, "c", "time", "", plain)}{text_with("To", form, "d", "time", "", plain)}</div>
                })}
                <p class="muted small">"A night shift ends the next day: 20:00 to 08:00. Days already worked keep the times they had."</p>
                <ErrorNote error=error/>
            </div></div>
            <div class="sheet-foot">
                {(!is_new).then(|| view! { <button class="btn danger" disabled=move || busy.get() on:click=move |_| {
                    save(format!("/staff-attendance/shifts/{}/remove", id.get_value()), json!({}), busy, error, move |_: Value| on_close.run(true));
                }>"Remove"</button> })}
                <button class="btn primary" disabled=move || busy.get() on:click=submit>"Save"</button>
            </div>
        </Sheet>
    }
}

#[component]
fn PersonSheet(person: StaffShift, shifts: Vec<ShiftInfo>, on_close: Callback<bool>) -> impl IntoView {
    let id = StoredValue::new(person.id.clone());
    // Someone without a shift yet: Sunday off is the usual.
    let off = if person.shift_id.is_none() && person.off_days.is_empty() { "7".to_owned() } else { person.off_days.clone() };
    let form = RwSignal::new(json!({"shift_id": person.shift_id.clone().unwrap_or_default(), "off_days": off, "checks_in": person.checks_in}));
    let (busy, error) = (RwSignal::new(false), RwSignal::new(None::<String>));
    let has_pin = RwSignal::new(person.has_pin);
    let pin = RwSignal::new(None::<String>);
    let name = person.name.clone();
    let new_pin = move |_| {
        save(format!("/staff-attendance/people/{}/pin", id.get_value()), json!({}), busy, error, move |v: Value| {
            pin.set(v["pin"].as_str().map(str::to_owned));
            has_pin.set(true);
        });
    };
    let no_pin = move |_| {
        busy.set(true);
        spawn_local(async move {
            match api::delete::<Value>(&format!("/staff-attendance/people/{}/pin", id.get_value())).await {
                Ok(_) => {
                    pin.set(None);
                    has_pin.set(false);
                }
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };
    let mut list = opts(&[("", "No shift")]);
    list.extend(shifts.iter().map(|s| (s.id.clone(), format!("{}, {}", s.name, s.parts.iter().map(part_text).collect::<Vec<_>>().join(", ")))));
    view! {
        <Sheet title=person.name.clone() on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body"><div>
                {tick("Checks in and out", form, "checks_in")}
                {select("Shift", form, "shift_id", list)}
                <span class="label">"Weekly off"</span>
                <div class="chips" role="group" aria-label="Weekly off">{WEEK.into_iter().map(|(k, n)| {
                    let on = move || get_str(form, "off_days").split(',').any(|d| d == k);
                    view! { <button class="chip" class:on=on aria-pressed=move || on().to_string() on:click=move |_| {
                        let now = get_str(form, "off_days");
                        let mut days: Vec<&str> = now.split(',').filter(|d| !d.is_empty() && *d != k).collect();
                        if !on() { days.push(k); }
                        let days = days.join(",");
                        form.update(|f| f["off_days"] = json!(days));
                    }>{n}</button> }
                }).collect_view()}</div>
                <p class="muted small">"This counts from today. Days before stay as they were."</p>
            </div>
            {person.checks_in.then(|| view! { <div>
                <span class="label">"PIN for the attendance screen"</span>
                {move || match pin.get() {
                    Some(p) => view! { <p class="pair-code mono">{p}</p><p class="muted small">{format!("Give this to {name}. It is not shown again.")}</p> }.into_any(),
                    None => view! { <p class="muted small">{if has_pin.get() { "They have a PIN. If it is forgotten, make a new one." } else { "For someone without a phone: they check in on the screen at the desk." }}</p> }.into_any(),
                }}
                <div class="toolbar">
                    <button class="btn" disabled=move || busy.get() on:click=new_pin>{move || if has_pin.get() { "New PIN" } else { "Give a PIN" }}</button>
                    {move || has_pin.get().then(|| view! { <button class="btn ghost" disabled=move || busy.get() on:click=no_pin>"Remove PIN"</button> })}
                </div>
            </div> })}
            <div><ErrorNote error=error/></div></div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                    save(format!("/staff-attendance/people/{}/shift", id.get_value()), form.get_untracked(), busy, error, move |_: Value| on_close.run(true));
                }>"Save"</button>
            </div>
        </Sheet>
    }
}
