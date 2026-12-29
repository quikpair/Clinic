//! Leave (doc 13): one's own, and for the manager what waits, holidays, the kinds of leave, and the roster.

use super::attendance::{month_name, short_day};
use super::bills::today;
use super::settings::{Sheet, get_str, loading, opts, save, select, text, text_with, tick};
use super::stock::get;
use crate::api::{self, Data};
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Icon, initials, rs};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

const TABLES: &[&str] = &["leave_requests", "leave_types", "holidays", "roster_entries"];

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Kind {
    id: String,
    name: String,
    days_a_year: i64,
    is_paid: i64,
    is_active: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Balance {
    #[serde(flatten)]
    kind: Kind,
    used_halves: i64,
    left: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Request {
    id: String,
    user_name: Option<String>,
    type_name: Option<String>,
    from_day: String,
    to_day: String,
    is_half: i64,
    is_paid: i64,
    reason: Option<String>,
    status: String,
    decided_name: Option<String>,
    decision_note: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct MyLeaveData {
    balances: Vec<Balance>,
    requests: Vec<Request>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Waiting {
    #[serde(flatten)]
    request: Request,
    left: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Board {
    open: Vec<Waiting>,
    rest: Vec<Request>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(super) struct Human {
    pub id: String,
    pub name: String,
    pub role: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Holiday {
    id: String,
    clinic_name: Option<String>,
    day: String,
    name: String,
}

/// "Thu 24 December".
pub(super) fn long_day(d: &str) -> String {
    let m = month_name(d);
    format!("{} {}", short_day(d), m.split(' ').next().unwrap_or_default())
}

impl Request {
    fn when(&self) -> String {
        match (self.from_day == self.to_day, self.is_half == 1) {
            (_, true) => format!("{}, half a day", long_day(&self.from_day)),
            (true, _) => long_day(&self.from_day),
            _ => format!("{} to {}", long_day(&self.from_day), long_day(&self.to_day)),
        }
    }
    fn badge(&self) -> (&'static str, &'static str) {
        match self.status.as_str() {
            "approved" => ("ok", "Approved"),
            "rejected" => ("bad", "Not approved"),
            "cancelled" => ("muted", "Taken back"),
            _ => ("warn", "Waiting"),
        }
    }
    fn kind(&self) -> String {
        let name = self.type_name.clone().unwrap_or_else(|| "Leave".into());
        if self.is_paid == 0 && !name.contains("without pay") { format!("{name}, without pay") } else { name }
    }
}

fn no() -> Signal<bool> {
    Signal::derive(|| false)
}

// ---------------------------------------------------------------- one's own

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Slip {
    run_id: String,
    month: String,
    net: i64,
}

/// On My attendance.
#[component]
pub fn MyLeave() -> impl IntoView {
    let data = RwSignal::new(None::<MyLeaveData>);
    let error = RwSignal::new(None::<String>);
    let asking = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let load = move || get("/my/leave".into(), data, error);
    load();
    crate::live::refresh(TABLES, 300, load);
    view! {
        <ErrorNote error=error/>
        <div class="panel">
            <div class="section spread"><span class="section-title">"My leave"</span>
                <button class="btn small primary" on:click=move |_| asking.set(true)>"Ask for leave"</button></div>
            {move || data.get().map(|d| {
                let left: Vec<_> = d.balances.iter().filter_map(|b| b.left.clone().map(|l| (b.kind.name.clone(), l))).collect();
                view! {
                    <div class="panel section plain-tally"><dl class="tally">{left.into_iter().map(|(n, l)| view! { <div><dt>{n}</dt><dd>{l}<span class="muted small">" left"</span></dd></div> }).collect_view()}</dl></div>
                    <div class="list">{d.requests.into_iter().map(|r| {
                        let (tone, label) = r.badge();
                        let note = r.decision_note.clone().or(r.reason.clone());
                        let back = r.status == "open" || (r.status == "approved" && r.from_day > today());
                        let id = StoredValue::new(r.id.clone());
                        view! { <div class="li"><div class="grow"><strong>{r.when()}</strong><div class="sub">{r.kind()}{note.map(|n| format!(": {n}"))}</div></div>
                            <Badge tone=tone>{label}</Badge>
                            {back.then(|| view! { <button class="btn small" disabled=move || busy.get() on:click=move |_| {
                                save(format!("/my/leave/{}/cancel", id.get_value()), json!({}), busy, error, move |_: Value| load());
                            }>"Take back"</button> })}</div> }
                    }).collect_view()}</div>
                }
            })}
        </div>
        <MySlips/>
        {move || asking.get().then(|| {
            let kinds = data.with_untracked(|d| d.as_ref().map(|d| d.balances.iter().filter(|b| b.kind.is_active == 1).map(|b| {
                (b.kind.id.clone(), match &b.left { Some(l) => format!("{}, {l} left", b.kind.name), None => b.kind.name.clone() })
            }).collect::<Vec<_>>()).unwrap_or_default());
            view! { <LeaveSheet kinds=kinds people=vec![] on_close=Callback::new(move |sent: bool| { asking.set(false); if sent { load(); } })/> }
        })}
    }
}

/// One's own salary slips: on My attendance, and on Time off for a doctor who does not check in. Nothing when there are none.
#[component]
pub fn MySlips() -> impl IntoView {
    let slips = RwSignal::new(None::<Vec<Slip>>);
    let error = RwSignal::new(None::<String>);
    let quiet = RwSignal::new(None::<String>);
    get("/my/slips".into(), slips, quiet);
    let open_slip = move |run: String| {
        spawn_local(async move {
            match api::get::<Data<Value>>(&format!("/my/slips/{run}")).await {
                Ok(d) => api::open(d.data["url"].as_str().unwrap_or_default()),
                Err(e) => error.set(Some(e)),
            }
        })
    };
    view! {
        <ErrorNote error=error/>
        {move || slips.get().filter(|s| !s.is_empty()).map(|s| view! {
            <div class="panel"><div class="list-head">"Salary slips"</div><div class="list">{s.into_iter().map(|s| {
                let run = s.run_id.clone();
                view! { <button class="li" on:click=move |_| open_slip(run.clone())><span class="grow"><strong>{month_name(&s.month)}</strong></span><b class="mono">{rs(s.net)}</b></button> }
            }).collect_view()}</div></div>
        })}
    }
}

/// `people`: a manager writes it for one of them.
#[component]
fn LeaveSheet(kinds: Vec<(String, String)>, people: Vec<Human>, on_close: Callback<bool>) -> impl IntoView {
    let own = people.is_empty();
    let form = RwSignal::new(json!({
        "user_id": people.first().map(|p| p.id.clone()), "type_id": kinds.first().map(|k| k.0.clone()), "from_day": today(), "to_day": today(), "half": false, "reason": "",
    }));
    let (busy, error) = (RwSignal::new(false), RwSignal::new(None::<String>));
    let one = Memo::new(move |_| get_str(form, "from_day") == get_str(form, "to_day"));
    view! {
        <Sheet title=if own { "Ask for leave" } else { "Give leave" } on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body"><div>
                {(!own).then(|| select("Who", form, "user_id", people.iter().map(|p| (p.id.clone(), format!("{}, {}", p.name, p.role))).collect()))}
                {select("Kind of leave", form, "type_id", kinds)}
                <div class="set-two">{text_with("From", form, "from_day", "date", "", no())}{text_with("To", form, "to_day", "date", "", no())}</div>
                {move || one.get().then(|| tick("Only half a day", form, "half"))}
                {text(if own { "Why?" } else { "Note" }, form, "reason")}
                {(!own).then(|| view! { <p class="muted small">"It is approved at once, and they are told."</p> })}
                <ErrorNote error=error/>
            </div></div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                    let mut body = form.get_untracked();
                    if !one.get_untracked() { body["half"] = json!(false); }
                    save(if own { "/my/leave" } else { "/staff-leave/give" }.into(), body, busy, error, move |_: Value| on_close.run(true));
                }>{if own { "Send to manager" } else { "Give leave" }}</button>
            </div>
        </Sheet>
    }
}

// ---------------------------------------------------------------- the manager

#[component]
pub fn LeaveTab() -> impl IntoView {
    let data = RwSignal::new(None::<Board>);
    let people = RwSignal::new(None::<Vec<Human>>);
    let kinds = RwSignal::new(None::<Vec<Kind>>);
    let error = RwSignal::new(None::<String>);
    let said = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let refusing = RwSignal::new(None::<Request>);
    let giving = RwSignal::new(false);
    let load = move || {
        get("/staff-leave".into(), data, error);
        get("/staff-leave/types".into(), kinds, error);
    };
    load();
    get("/staff-people".into(), people, error);
    crate::live::refresh(TABLES, 300, load);
    let answered = move |v: Value| {
        let n = v["bookings"].as_i64().unwrap_or(0);
        said.set((n > 0).then(|| format!("{n} {} on those days. Move them in Bookings.", if n == 1 { "patient is booked" } else { "patients are booked" })));
        load();
    };
    view! {
        <ErrorNote error=error/>
        {move || said.get().map(|s| view! { <div class="note warn" role="status">{s}</div> })}
        <div class="toolbar"><button class="btn primary" on:click=move |_| giving.set(true)>"Give leave"</button></div>
        {move || match data.get() {
            None => view! { <div class="panel">{loading()}</div> }.into_any(),
            Some(b) => view! {
                <div class="panel"><div class="list-head">{format!("To answer ({})", b.open.len())}</div>
                    {if b.open.is_empty() { view! { <Empty title="Nobody is waiting"/> }.into_any() } else { view! { <div class="list">{b.open.into_iter().map(|w| {
                        let r = w.request;
                        let (id, no) = (StoredValue::new(r.id.clone()), StoredValue::new(r.clone()));
                        let name = r.user_name.clone().unwrap_or_default();
                        view! { <div class="li who-row"><span class="avatar">{initials(&name)}</span>
                            <div class="grow"><strong>{name}</strong><div class="sub">{r.when()}</div>
                                <div class="sub">{r.kind()}{w.left.map(|l| format!(", {l} left after this"))}{r.reason.clone().map(|n| format!(": {n}"))}</div></div>
                            <button class="btn small" on:click=move |_| refusing.set(Some(no.get_value()))>"Refuse"</button>
                            <button class="btn small primary" disabled=move || busy.get() on:click=move |_| {
                                save(format!("/staff-leave/{}/decide", id.get_value()), json!({"yes": true}), busy, error, answered);
                            }>"Approve"</button></div> }
                    }).collect_view()}</div> }.into_any() }}
                </div>
                {(!b.rest.is_empty()).then(|| view! { <div class="panel"><div class="list-head">"Answered"</div><div class="list">{b.rest.into_iter().map(|r| {
                    let (tone, label) = r.badge();
                    let id = StoredValue::new(r.id.clone());
                    let back = r.status == "approved";
                    let by = r.decided_name.clone().map(|n| format!(", by {n}"));
                    view! { <div class="li"><div class="grow"><strong>{r.user_name.clone()}</strong><div class="sub">{format!("{}, {}", r.when(), r.kind())}{by}{r.decision_note.clone().map(|n| format!(": {n}"))}</div></div>
                        <Badge tone=tone>{label}</Badge>
                        {back.then(|| view! { <button class="btn small" disabled=move || busy.get() on:click=move |_| {
                            save(format!("/staff-leave/{}/cancel", id.get_value()), json!({}), busy, error, move |_: Value| load());
                        }>"Take back"</button> })}</div> }
                }).collect_view()}</div></div> })}
            }.into_any(),
        }}
        <div class="set-two shifts"><Holidays/><Kinds kinds=kinds reload=Callback::new(move |()| load())/></div>
        {move || refusing.get().map(|r| view! { <RefuseSheet r=r on_close=Callback::new(move |done: bool| { refusing.set(None); if done { load(); } })/> })}
        {move || giving.get().then(|| {
            let k = kinds.get_untracked().unwrap_or_default().into_iter().filter(|k| k.is_active == 1).map(|k| (k.id, k.name)).collect();
            view! { <LeaveSheet kinds=k people=people.get_untracked().unwrap_or_default() on_close=Callback::new(move |done: bool| { giving.set(false); if done { load(); } })/> }
        })}
    }
}

#[component]
fn RefuseSheet(r: Request, on_close: Callback<bool>) -> impl IntoView {
    let form = RwSignal::new(json!({"yes": false, "note": ""}));
    let (busy, error) = (RwSignal::new(false), RwSignal::new(None::<String>));
    let id = StoredValue::new(r.id.clone());
    view! {
        <Sheet title="Refuse this leave" on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body"><div>
                <p>{format!("{}, {}", r.user_name.clone().unwrap_or_default(), r.when())}</p>
                {text_with("Why not?", form, "note", "text", "They see this.", no())}
                <ErrorNote error=error/>
            </div></div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() || get_str(form, "note").trim().is_empty() on:click=move |_| {
                    save(format!("/staff-leave/{}/decide", id.get_value()), form.get_untracked(), busy, error, move |_: Value| on_close.run(true));
                }>"Refuse"</button>
            </div>
        </Sheet>
    }
}

#[component]
fn Holidays() -> impl IntoView {
    let year = RwSignal::new(today()[..4].parse::<i64>().unwrap_or(2026));
    let data = RwSignal::new(None::<Vec<Holiday>>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let form = RwSignal::new(json!({"day": "", "name": ""}));
    let load = move || get(format!("/staff-leave/holidays?year={}", year.get_untracked()), data, error);
    Effect::new(move |_| {
        year.track();
        load();
    });
    view! {
        <div class="panel">
            <div class="section spread"><span class="section-title">"Holidays"</span>
                <div class="row"><button class="btn icon small" aria-label="Year before" on:click=move |_| year.update(|y| *y -= 1)>"‹"</button>
                    <strong>{move || year.get()}</strong>
                    <button class="btn icon small" aria-label="Next year" on:click=move |_| year.update(|y| *y += 1)>"›"</button></div></div>
            <div class="list">{move || data.get().map(|v| if v.is_empty() { view! { <Empty title="No holidays yet" hint="On a holiday nobody is absent, and salary by the month is not cut."/> }.into_any() } else {
                v.into_iter().map(|h| {
                    let id = StoredValue::new(h.id.clone());
                    view! { <div class="li"><div class="grow"><strong>{h.name.clone()}</strong><div class="sub">{long_day(&h.day)}{h.clinic_name.clone().map(|c| format!(", {c}"))}</div></div>
                        <button class="btn small" aria-label=format!("Remove {}", h.name) disabled=move || busy.get() on:click=move |_| {
                            save(format!("/staff-leave/holidays/{}/remove", id.get_value()), json!({}), busy, error, move |_: Value| load());
                        }>"Remove"</button></div> }
                }).collect_view().into_any()
            })}</div>
            <div class="section">
                <div class="set-two">{text_with("Day", form, "day", "date", "", no())}{text("Name", form, "name")}</div>
                <ErrorNote error=error/>
                <button class="btn" disabled=move || busy.get() || get_str(form, "day").is_empty() || get_str(form, "name").trim().is_empty() on:click=move |_| {
                    let day = get_str(form, "day");
                    save("/staff-leave/holidays".into(), form.get_untracked(), busy, error, move |_: Value| {
                        form.set(json!({"day": "", "name": ""}));
                        if let Ok(y) = day[..4].parse() { year.set(y); }
                    });
                }>"Add holiday"</button>
            </div>
        </div>
    }
}

#[component]
fn Kinds(kinds: RwSignal<Option<Vec<Kind>>>, reload: Callback<()>) -> impl IntoView {
    let open = RwSignal::new(None::<Kind>);
    view! {
        <div class="panel">
            <div class="section spread"><span class="section-title">"Kinds of leave"</span>
                <button class="btn small" on:click=move |_| open.set(Some(Kind { id: String::new(), name: String::new(), days_a_year: 12, is_paid: 1, is_active: 1 }))><Icon name="plus"/>"New kind"</button></div>
            <div class="list">{move || kinds.get().unwrap_or_default().into_iter().map(|k| {
                let v = k.clone();
                let days = if k.days_a_year == 0 { "as many as needed".to_owned() } else { format!("{} days a year", k.days_a_year) };
                view! { <button class="li" on:click=move |_| open.set(Some(v.clone()))><span class="grow"><strong>{k.name}</strong><div class="sub">{format!("{days}, {}", if k.is_paid == 1 { "with pay" } else { "without pay" })}</div></span>
                    {(k.is_active == 0).then(|| view! { <Badge tone="muted">"Not in use"</Badge> })}</button> }
            }).collect_view()}</div>
        </div>
        {move || open.get().map(|k| {
            let form = RwSignal::new(json!({"id": k.id, "name": k.name, "days": k.days_a_year.to_string(), "is_paid": k.is_paid == 1, "is_active": k.is_active == 1}));
            let (busy, error) = (RwSignal::new(false), RwSignal::new(None::<String>));
            view! {
                <Sheet title="Kind of leave" on_close=Callback::new(move |_| open.set(None))>
                    <div class="sheet-body"><div>
                        {text("Name", form, "name")}
                        {text_with("Days a year", form, "days", "number", "0: as many as needed. Counted from January to December.", no())}
                        {tick("With pay", form, "is_paid")}{tick("In use", form, "is_active")}
                        <ErrorNote error=error/>
                    </div></div>
                    <div class="sheet-foot"><button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                        let mut body = form.get_untracked();
                        let Ok(n) = get_str(form, "days").trim().parse::<i64>() else { error.set(Some("Give the days a year".into())); return };
                        body["days_a_year"] = json!(n);
                        save("/staff-leave/types".into(), body, busy, error, move |_: Value| { open.set(None); reload.run(()); });
                    }>"Save"</button></div>
                </Sheet>
            }
        })}
    }
}

// ---------------------------------------------------------------- the roster

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Cell {
    shift_id: Option<String>,
    shift: String,
    off: bool,
    own: bool,
    note: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Row {
    id: String,
    name: String,
    role: String,
    cells: Vec<Cell>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct ShiftName {
    id: String,
    name: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct RosterData {
    days: Vec<String>,
    shifts: Vec<ShiftName>,
    people: Vec<Row>,
}

fn monday(day: &str) -> String {
    let back = clinicflow_domain::booking::weekday(day).unwrap_or(1) - 1;
    clinicflow_domain::booking::add_days(day, -(back as i64)).unwrap_or_else(|| day.to_owned())
}

#[component]
pub fn RosterTab() -> impl IntoView {
    let from = RwSignal::new(monday(&today()));
    let data = RwSignal::new(None::<RosterData>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let pick = RwSignal::new(None::<(String, String, String, String)>);
    let load = move || get(format!("/staff-roster?from={}", from.get_untracked()), data, error);
    Effect::new(move |_| {
        from.track();
        load();
    });
    crate::live::refresh(&["roster_entries", "staff_shifts", "shifts", "holidays", "leave_requests"], 300, load);
    let step = move |n: i64| from.update(|f| *f = clinicflow_domain::booking::add_days(f, n).unwrap_or_else(|| f.clone()));
    let over = move || clinicflow_domain::booking::add_days(&from.get(), 6).is_some_and(|l| l < today());
    view! {
        <div class="toolbar">
            <div class="row"><button class="btn icon small" aria-label="Week before" on:click=move |_| step(-7)>"‹"</button>
                <strong>{move || format!("Week from {}", long_day(&from.get()))}</strong>
                <button class="btn icon small" aria-label="Next week" on:click=move |_| step(7)>"›"</button></div>
            <button class="btn" disabled=move || busy.get() || over() on:click=move |_| {
                save("/staff-roster/copy".into(), json!({"from": from.get_untracked()}), busy, error, move |_: Value| load());
            }>"Same as the week before"</button>
        </div>
        <ErrorNote error=error/>
        {move || data.get().map(|r| {
            if r.people.is_empty() { return view! { <div class="panel"><Empty title="Nobody yet"/></div> }.into_any(); }
            let days = r.days.clone();
            view! {
                <div class="panel table-wrap" tabindex="0" role="region" aria-label="Roster"><table class="month roster">
                    <thead><tr><th class="n" scope="col">"Name"</th>{days.iter().map(|d| view! { <th scope="col">{short_day(d)}</th> }).collect_view()}</tr></thead>
                    <tbody>{r.people.into_iter().map(|p| {
                        let (id, name) = (p.id.clone(), p.name.clone());
                        view! { <tr><th class="n" scope="row">{p.name}<div class="sub">{p.role}</div></th>
                            {p.cells.into_iter().zip(days.clone()).map(|(c, day)| {
                                let words = c.note.clone().unwrap_or_else(|| if c.off { "Off".into() } else if c.shift.is_empty() { "No shift".into() } else { c.shift.clone() });
                                let now = if !c.own { "usual".to_owned() } else { c.shift_id.clone().unwrap_or_else(|| "off".into()) };
                                let to = (id.clone(), name.clone(), day.clone(), now);
                                let quiet = c.off || c.note.is_some() || c.shift.is_empty();
                                view! { <td><button class="rcell" class:own=c.own class:quiet=quiet aria-label=format!("{name}, {}: {words}", long_day(&day)) on:click=move |_| pick.set(Some(to.clone()))>{words.clone()}</button></td> }
                            }).collect_view()}</tr> }
                    }).collect_view()}</tbody>
                </table></div>
                <p class="muted small">"Press a day to change it. Days in blue differ from the person's usual week."</p>
            }.into_any()
        })}
        {move || pick.get().map(|(user, name, day, now)| {
            let mut choices = opts(&[("usual", "As in the usual week"), ("off", "Off")]);
            choices.extend(data.with_untracked(|d| d.as_ref().map(|d| d.shifts.iter().map(|s| (s.id.clone(), s.name.clone())).collect::<Vec<_>>()).unwrap_or_default()));
            let form = RwSignal::new(json!({"user_id": user, "day": day, "what": now}));
            view! {
                <Sheet title=format!("{name}, {}", long_day(&day)) on_close=Callback::new(move |_| pick.set(None))>
                    <div class="sheet-body"><div>{select("Works", form, "what", choices)}<ErrorNote error=error/></div></div>
                    <div class="sheet-foot"><button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                        save("/staff-roster".into(), form.get_untracked(), busy, error, move |_: Value| { pick.set(None); load(); });
                    }>"Save"</button></div>
                </Sheet>
            }
        })}
    }
}
