//! Settings › Doctors and the doctor's own "My time off" (mock-up docs/mockups/patients-doctors.html):
//! doctors, where they consult and their fees, weekly hours (time slots or token sessions), time off and requests.

use super::settings::{Sheet, get_str, loading, opts, save, select, text, text_with, tick};
use crate::api::{self, Data};
use crate::util::ago_text;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Icon, parse_rupees, rs};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct DoctorClinic {
    clinic_id: String,
    clinic_name: String,
    department_id: Option<String>,
    department_name: Option<String>,
    token_prefix: Option<String>,
    consultation_fee: Option<i64>,
    follow_up_fee: Option<i64>,
    follow_up_days: Option<i64>,
    is_bookable_online: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Doctor {
    id: String,
    title: Option<String>,
    name: String,
    qualification: Option<String>,
    speciality: Option<String>,
    registration_no: Option<String>,
    registration_council: Option<String>,
    phone: Option<String>,
    email: Option<String>,
    user_id: Option<String>,
    status: String,
    clinics: Vec<DoctorClinic>,
}

impl Doctor {
    fn full_name(&self) -> String {
        match &self.title {
            Some(t) if !t.is_empty() => format!("{t} {}", self.name),
            _ => self.name.clone(),
        }
    }
    fn line(&self) -> String {
        let mut p: Vec<String> = [self.qualification.clone(), self.speciality.clone()].into_iter().flatten().filter(|s| !s.is_empty()).collect();
        if let Some(r) = &self.registration_no {
            p.push(format!("Reg. {}{r}", self.registration_council.clone().map(|c| format!("{c} ")).unwrap_or_default()));
        }
        p.join(", ")
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Request {
    id: String,
    doctor_name: String,
    #[serde(rename = "type")]
    kind: String,
    clinic_name: Option<String>,
    starts_at: String,
    ends_at: String,
    reason: Option<String>,
    status: String,
    created_at: i64,
    decided_by_name: Option<String>,
    decision_note: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct TimeOff {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    clinic_name: Option<String>,
    starts_at: String,
    ends_at: String,
    reason: Option<String>,
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// "2026-12-27" → "27 Dec"
fn day(d: &str) -> String {
    let m = d.get(5..7).and_then(|m| m.parse::<usize>().ok()).filter(|m| (1..=12).contains(m));
    match (d.get(8..10).and_then(|x| x.parse::<u32>().ok()), m) {
        (Some(dd), Some(m)) => format!("{dd} {}", MONTHS[m - 1]),
        _ => d.to_owned(),
    }
}

/// "17:00" → "5:00 pm"
fn time(t: &str) -> String {
    let (h, m) = t.split_once(':').unwrap_or((t, "00"));
    let h: u32 = h.parse().unwrap_or(0);
    let (h12, ap) = match h {
        0 => (12, "am"),
        1..=11 => (h, "am"),
        12 => (12, "pm"),
        _ => (h - 12, "pm"),
    };
    format!("{h12}:{m} {ap}")
}

fn kind_label(k: &str) -> &'static str {
    match k {
        "leave" => "Leave",
        "blocked" => "Blocked",
        "extra" => "Extra session",
        _ => "Time off",
    }
}

/// "Leave, 2 Jan – 4 Jan" or "Blocked, 27 Dec, 9:00 am–11:00 am"
fn period(kind: &str, a: &str, b: &str) -> String {
    let (da, db) = (&a[..10.min(a.len())], &b[..10.min(b.len())]);
    let dates = if da == db { day(da) } else { format!("{} – {}", day(da), day(db)) };
    if kind == "leave" {
        format!("{}, {dates}", kind_label(kind))
    } else {
        format!("{}, {dates}, {}–{}", kind_label(kind), time(a.get(11..).unwrap_or("")), time(b.get(11..).unwrap_or("")))
    }
}

fn status_badge(s: &str) -> (&'static str, &'static str) {
    match s {
        "pending" => ("warn", "Waiting"),
        "approved" => ("ok", "Approved"),
        "rejected" => ("bad", "Declined"),
        "cancelled" => ("muted", "Withdrawn"),
        _ => ("", ""),
    }
}

// ---------------------------------------------------------------- Settings › Doctors

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct ClinicRow {
    id: String,
    name: String,
}

#[component]
pub fn DoctorsPart() -> impl IntoView {
    let list = RwSignal::new(None::<Vec<Doctor>>);
    let pending = RwSignal::new(Vec::<Request>::new());
    let error = RwSignal::new(None::<String>);
    let open = RwSignal::new(None::<String>);
    let adding = RwSignal::new(false);
    let search = RwSignal::new(String::new());
    let reload = move || {
        super::settings::load("/admin/doctors", list, error);
        spawn_local(async move {
            if let Ok(d) = api::get::<Data<Vec<Request>>>("/admin/doctors/requests").await {
                pending.set(d.data);
            }
        });
    };
    reload();
    view! {
        <ErrorNote error=error/>
        {move || match open.get() {
            Some(id) => view! { <DoctorDetail id=id open=open on_changed=Callback::new(move |_| reload())/> }.into_any(),
            None => view! {
                {move || (!pending.get().is_empty()).then(|| view! {
                    <div class="panel">
                        <div class="section"><span class="section-title">{format!("Time off requests ({})", pending.get().len())}</span></div>
                        <div class="list">{pending.get().into_iter().map(|r| view! {
                            <div class="li"><span class="grow"><strong>{r.doctor_name.clone()}</strong>
                                <div class="sub">{format!("{}, {}, asked {}", period(&r.kind, &r.starts_at, &r.ends_at), r.clinic_name.clone().unwrap_or_else(|| "All clinics".into()), ago_text(r.created_at))}</div></span>
                                <ReviewButton r=r on_done=Callback::new(move |_| reload())/>
                            </div>
                        }).collect_view()}</div>
                    </div>
                })}
                <div class="panel">
                    <div class="section spread">
                        <input class="input set-search" aria-label="Search doctors" placeholder="Search doctors" prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))/>
                        <button class="btn primary" on:click=move |_| adding.set(true)><Icon name="plus"/>"Add doctor"</button>
                    </div>
                    {move || match list.get() {
                        None => loading(),
                        Some(ds) if ds.is_empty() => view! { <Empty title="No doctors yet" hint="Add a doctor, then where they consult and their hours."/> }.into_any(),
                        Some(ds) => {
                            let s = search.get().to_lowercase();
                            view! { <div style="--cols:minmax(220px,1.4fr) minmax(150px,1fr) minmax(200px,2fr) 110px">
                            <div class="thead" aria-hidden="true"><span>"Doctor"</span><span>"Speciality"</span><span>"Clinics and fees"</span><span></span></div>
                            <div class="list">{ds.into_iter().filter(|d| s.is_empty() || d.name.to_lowercase().contains(&s) || d.speciality.clone().unwrap_or_default().to_lowercase().contains(&s)).map(|d| {
                                let id = d.id.clone();
                                let fees = d.clinics.iter().map(|c| format!("{} {}", c.clinic_name, c.consultation_fee.map(rs).unwrap_or_else(|| "—".into()))).collect::<Vec<_>>().join(", ");
                                let fees = if fees.is_empty() { "No clinic yet".to_owned() } else { fees };
                                view! {
                                    <button class="li trow" on:click=move |_| open.set(Some(id.clone()))>
                                        <span class="who-cell grow"><span class="avatar" aria-hidden="true">{clinicflow_ui_kit::initials(&d.full_name())}</span>
                                            <span class="grow"><strong>{d.full_name()}</strong>
                                                <div class="sub side">{d.speciality.clone()}</div>
                                                <div class="sub side">{fees.clone()}</div></span></span>
                                        <span class="x">{d.speciality.clone()}</span>
                                        <span class="x">{fees}</span>
                                        {(d.status != "active").then(|| view! { <Badge tone="muted">"Not in use"</Badge> })}
                                    </button>
                                }
                            }).collect_view()}</div></div> }.into_any()
                        }
                    }}
                </div>
                {move || adding.get().then(|| view! {
                    <DoctorSheet who=None on_close=Callback::new(move |id: Option<String>| { adding.set(false); reload(); if let Some(id) = id { open.set(Some(id)); } })/>
                })}
            }.into_any(),
        }}
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct DoctorPage {
    doctor: Doctor,
    time_off: Vec<TimeOff>,
    requests: Vec<Request>,
}

#[derive(Clone, Copy, PartialEq)]
enum DTab {
    Clinics,
    Hours,
    TimeOff,
}

#[component]
fn DoctorDetail(id: String, open: RwSignal<Option<String>>, on_changed: Callback<()>) -> impl IntoView {
    let page = RwSignal::new(None::<DoctorPage>);
    let error = RwSignal::new(None::<String>);
    let tab = RwSignal::new(DTab::Clinics);
    let editing = RwSignal::new(false);
    let rid = id.clone();
    let reload = move || {
        let id = rid.clone();
        spawn_local(async move {
            match api::get::<Data<DoctorPage>>(&format!("/admin/doctors/{id}")).await {
                Ok(d) => page.set(Some(d.data)),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    reload();
    let reload = Callback::new(move |_: ()| {
        reload();
        on_changed.run(());
    });
    view! {
        <ErrorNote error=error/>
        {move || page.get().map(|p| {
            let d = p.doctor.clone();
            view! {
                <div class="panel">
                    <div class="section spread">
                        <div class="grow">
                            <button class="btn ghost small" on:click=move |_| open.set(None)>"‹ Doctors"</button>
                            <h2 class="pname">{d.full_name()}</h2>
                            <div class="muted">{d.line()}</div>
                        </div>
                        <button class="btn" on:click=move |_| editing.set(true)>"Edit doctor"</button>
                    </div>
                </div>
                <div class="tabs" role="tablist">
                    {[(DTab::Clinics, "Clinics & fees"), (DTab::Hours, "Hours"), (DTab::TimeOff, "Time off")].into_iter().map(|(t, l)| view! {
                        <button role="tab" class="tab" class:on=move || tab.get() == t aria-selected=move || (tab.get() == t).to_string() on:click=move |_| tab.set(t)>{l}</button>
                    }).collect_view()}
                </div>
                {match tab.get() {
                    DTab::Clinics => view! { <ClinicsFees d=d.clone() reload=reload/> }.into_any(),
                    DTab::Hours => view! { <Hours d=d.clone()/> }.into_any(),
                    DTab::TimeOff => view! { <TimeOffTab d=d.clone() time_off=p.time_off.clone() requests=p.requests.clone() reload=reload/> }.into_any(),
                }}
                {move || editing.get().then(|| view! {
                    <DoctorSheet who=Some(d.clone()) on_close=Callback::new(move |changed: Option<String>| { editing.set(false); if changed.is_some() { reload.run(()); } })/>
                })}
            }
        })}
    }
}

#[component]
fn DoctorSheet(who: Option<Doctor>, on_close: Callback<Option<String>>) -> impl IntoView {
    let form = RwSignal::new(match &who {
        Some(d) => json!({"title": d.title, "name": d.name, "qualification": d.qualification, "speciality": d.speciality, "registration_no": d.registration_no,
            "registration_council": d.registration_council, "phone": d.phone, "email": d.email, "user_id": d.user_id.clone().unwrap_or_default(), "status": d.status}),
        None => json!({"title": "Dr.", "user_id": "", "status": "active"}),
    });
    let staff = RwSignal::new(Vec::<(String, String)>::new());
    spawn_local(async move {
        if let Ok(d) = api::get::<Data<Vec<Value>>>("/admin/staff").await {
            let mut v = vec![(String::new(), "No login".to_owned())];
            v.extend(
                d.data
                    .iter()
                    .filter_map(|s| Some((s["id"].as_str()?.to_owned(), format!("{}, {}", s["name"].as_str()?, s["email"].as_str().unwrap_or_default())))),
            );
            staff.set(v);
        }
    });
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let path = match &who {
        Some(d) => format!("/admin/doctors/{}", d.id),
        None => "/admin/doctors".into(),
    };
    view! {
        <Sheet title=if who.is_some() { "Edit doctor" } else { "Add doctor" } on_close=Callback::new(move |_| on_close.run(None))>
            <div class="sheet-body">
                <div>
                    <div class="set-two">{text("Title", form, "title")}{text("Name", form, "name")}</div>
                    <div class="set-two">{text("Qualification", form, "qualification")}{text("Speciality", form, "speciality")}</div>
                    <div class="set-two">{text("Registration no.", form, "registration_no")}{text("Council", form, "registration_council")}</div>
                    <div class="set-two">{text_with("Phone", form, "phone", "tel", "", Signal::derive(|| false))}{text_with("Email", form, "email", "email", "", Signal::derive(|| false))}</div>
                    {move || select("Their staff login", form, "user_id", staff.get())}
                    <span class="hint">"Optional. With a login the doctor sees their own patients and can ask for time off."</span>
                    {select("Status", form, "status", opts(&[("active", "In use"), ("inactive", "Not in use")]))}
                    <ErrorNote error=error/>
                </div>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(None)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                    let mut body = form.get_untracked();
                    if body["user_id"] == json!("") {
                        body["user_id"] = Value::Null;
                    }
                    save(path.clone(), body, busy, error, move |d| on_close.run(d["id"].as_str().map(String::from)))
                }>"Save"</button>
            </div>
        </Sheet>
    }
}

// ---------------------------------------------------------------- clinics & fees

#[component]
fn ClinicsFees(d: Doctor, reload: Callback<()>) -> impl IntoView {
    let editing = RwSignal::new(None::<Option<DoctorClinic>>);
    let error = RwSignal::new(None::<String>);
    let did = d.id.clone();
    let did2 = d.id.clone();
    let taken: Vec<String> = d.clinics.iter().map(|c| c.clinic_id.clone()).collect();
    view! {
        <div class="panel">
            <div class="section spread">
                <span class="muted grow">"Where this doctor consults, the department and the consultation fee at each clinic."</span>
                <button class="btn small" on:click=move |_| editing.set(Some(None))><Icon name="plus"/>"Add clinic"</button>
            </div>
            <ErrorNote error=error/>
            {if d.clinics.is_empty() {
                view! { <Empty title="Not at any clinic yet" hint="Add the clinic where this doctor consults."/> }.into_any()
            } else {
                view! { <div class="list">{d.clinics.clone().into_iter().map(|c| {
                    let c2 = c.clone();
                    let (did, cid) = (did.clone(), c.clinic_id.clone());
                    view! {
                        <div class="li">
                            <span class="grow"><strong>{c.clinic_name.clone()}</strong>
                                <div class="sub">{format!("{}, Fee {}, Follow-up {} within {} days{}",
                                    c.department_name.clone().unwrap_or_else(|| "No department".into()),
                                    c.consultation_fee.map(rs).unwrap_or_else(|| "—".into()),
                                    c.follow_up_fee.map(rs).unwrap_or_else(|| "—".into()),
                                    c.follow_up_days.unwrap_or(0),
                                    c.token_prefix.clone().map(|p| format!(", Tokens {p}-01")).unwrap_or_default())}</div></span>
                            {if c.is_bookable_online == 1 { view! { <Badge tone="ok">"Bookable online"</Badge> } } else { view! { <Badge tone="muted">"Desk only"</Badge> } }}
                            <button class="btn small" on:click=move |_| editing.set(Some(Some(c2.clone())))>"Edit"</button>
                            <button class="btn small ghost" on:click=move |_| {
                                let busy = RwSignal::new(false);
                                save(format!("/admin/doctors/{did}/clinics/{cid}/remove"), json!({}), busy, error, move |_| reload.run(()));
                            }>"Remove"</button>
                        </div>
                    }
                }).collect_view()}</div> }.into_any()
            }}
            <p class="section muted small">"The fee here is what Check in adds; the \"Follow-up visit\" tick uses the follow-up fee."</p>
        </div>
        {move || editing.get().map(|c| view! {
            <FeeSheet doctor_id=did2.clone() start=c taken=taken.clone() on_close=Callback::new(move |changed: bool| { editing.set(None); if changed { reload.run(()); } })/>
        })}
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Dept {
    id: String,
    name: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct ClinicFull {
    departments: Vec<Dept>,
}

#[component]
fn FeeSheet(doctor_id: String, start: Option<DoctorClinic>, taken: Vec<String>, on_close: Callback<bool>) -> impl IntoView {
    let rupees = |v: Option<i64>| v.map(|p| if p % 100 == 0 { (p / 100).to_string() } else { format!("{:.2}", p as f64 / 100.0) }).unwrap_or_default();
    let editing = start.is_some();
    let form = RwSignal::new(match &start {
        Some(c) => {
            json!({"clinic_id": c.clinic_id, "department_id": c.department_id.clone().unwrap_or_default(), "fee": rupees(c.consultation_fee), "fu_fee": rupees(c.follow_up_fee),
            "follow_up_days": c.follow_up_days.unwrap_or(7).to_string(), "is_bookable_online": c.is_bookable_online == 1, "token_prefix": c.token_prefix})
        }
        None => json!({"clinic_id": "", "department_id": "", "fee": "", "fu_fee": "", "follow_up_days": "7", "is_bookable_online": false}),
    });
    let clinics = RwSignal::new(Vec::<(String, String)>::new());
    let depts = RwSignal::new(Vec::<(String, String)>::new());
    spawn_local(async move {
        if let Ok(d) = api::get::<Data<Vec<ClinicRow>>>("/admin/clinics").await {
            let list: Vec<(String, String)> = d.data.into_iter().filter(|c| editing || !taken.contains(&c.id)).map(|c| (c.id, c.name)).collect();
            if get_str(form, "clinic_id").is_empty()
                && let Some((id, _)) = list.first()
            {
                form.update(|f| f["clinic_id"] = json!(id));
            }
            clinics.set(list);
        }
    });
    Effect::new(move |_| {
        let c = get_str(form, "clinic_id");
        if c.is_empty() {
            return;
        }
        spawn_local(async move {
            if let Ok(d) = api::get::<Data<ClinicFull>>(&format!("/admin/clinics/{c}")).await {
                let mut v = vec![(String::new(), "No department".to_owned())];
                v.extend(d.data.departments.into_iter().map(|x| (x.id, x.name)));
                depts.set(v);
            }
        });
    });
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    view! {
        <Sheet title=if editing { "Clinic and fees" } else { "Add clinic" } on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <div>
                    {move || if editing {
                        view! { <p><strong>{start.clone().map(|c| c.clinic_name).unwrap_or_default()}</strong></p> }.into_any()
                    } else {
                        select("Clinic", form, "clinic_id", clinics.get()).into_any()
                    }}
                    {move || select("Department", form, "department_id", depts.get())}
                    <div class="set-two">
                        {text_with("Consultation fee (₹)", form, "fee", "text", "", Signal::derive(|| false))}
                        {text_with("Follow-up fee (₹)", form, "fu_fee", "text", "", Signal::derive(|| false))}
                    </div>
                    <div class="set-two">
                        {text_with("Follow-up within (days)", form, "follow_up_days", "number", "", Signal::derive(|| false))}
                        {text_with("Token letters", form, "token_prefix", "text", "Optional, e.g. AM → AM-01", Signal::derive(|| false))}
                    </div>
                    {tick("Bookable online", form, "is_bookable_online")}
                    <ErrorNote error=error/>
                </div>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                    let money = |k: &str| { let s = get_str(form, k); if s.trim().is_empty() { Ok(None) } else { parse_rupees(&s).map(Some).ok_or(()) } };
                    let (Ok(fee), Ok(fu)) = (money("fee"), money("fu_fee")) else {
                        error.set(Some("Fees: an amount in rupees, like 300 or 150.50".into()));
                        return;
                    };
                    let dept = get_str(form, "department_id");
                    let body = json!({
                        "clinic_id": get_str(form, "clinic_id"), "department_id": if dept.is_empty() { Value::Null } else { json!(dept) },
                        "consultation_fee": fee, "follow_up_fee": fu, "follow_up_days": get_str(form, "follow_up_days").trim().parse::<i64>().ok(),
                        "is_bookable_online": form.with_untracked(|f| f["is_bookable_online"].as_bool().unwrap_or(false)), "token_prefix": get_str(form, "token_prefix"),
                    });
                    save(format!("/admin/doctors/{doctor_id}/clinics"), body, busy, error, move |_| on_close.run(true))
                }>"Save"</button>
            </div>
        </Sheet>
    }
}

// ---------------------------------------------------------------- hours

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Session {
    weekday: i64,
    start_time: String,
    end_time: String,
    booking_mode: String,
    slot_minutes: i64,
    max_bookings: Option<i64>,
}

const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

fn session_line(s: &Session) -> String {
    let span = format!("{} – {}", time(&s.start_time), time(&s.end_time));
    if s.booking_mode == "token" {
        let part = if s.start_time.as_str() < "12:00" { ("Morning", 'M') } else { ("Evening", 'E') };
        format!("{span}, {} token session{}, Tokens {}1, {}2…", part.0, s.max_bookings.map(|m| format!(", up to {m}")).unwrap_or_default(), part.1, part.1)
    } else {
        format!("{span}, Time slots, {} min each", s.slot_minutes)
    }
}

#[component]
fn Hours(d: Doctor) -> impl IntoView {
    let clinic = RwSignal::new(d.clinics.first().map(|c| c.clinic_id.clone()).unwrap_or_default());
    let week = RwSignal::new(None::<Vec<Session>>);
    // The session being edited: (index in the week).
    let edit = RwSignal::new(None::<usize>);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let saved = RwSignal::new(false);
    let did = d.id.clone();
    Effect::new(move |_| {
        let c = clinic.get();
        let did = did.clone();
        week.set(None);
        edit.set(None);
        if c.is_empty() {
            return;
        }
        spawn_local(async move {
            match api::get::<Data<Vec<Session>>>(&format!("/admin/doctors/{did}/hours/{c}")).await {
                Ok(w) => week.set(Some(w.data)),
                Err(e) => error.set(Some(e)),
            }
        });
    });
    let did = d.id.clone();
    let copy_monday = move |_| {
        week.update(|w| {
            if let Some(w) = w {
                let monday: Vec<Session> = w.iter().filter(|s| s.weekday == 1).cloned().collect();
                w.retain(|s| s.weekday == 1 || s.weekday == 7);
                for day in 2..=6 {
                    w.extend(monday.iter().cloned().map(|mut s| {
                        s.weekday = day;
                        s
                    }));
                }
                w.sort_by(|a, b| (a.weekday, &a.start_time).cmp(&(b.weekday, &b.start_time)));
            }
        });
        edit.set(None);
        saved.set(false);
    };
    if d.clinics.is_empty() {
        return view! { <div class="panel"><Empty title="Add a clinic first" hint="Hours are set per clinic, under Clinics & fees."/></div> }.into_any();
    }
    let clinic_opts: Vec<(String, String)> = d.clinics.iter().map(|c| (c.clinic_id.clone(), c.clinic_name.clone())).collect();
    view! {
        <div class="panel">
            <div class="section spread">
                <div class="grow">{(clinic_opts.len() > 1).then(|| view! { <clinicflow_ui_kit::Chips options=clinic_opts.clone() selected=clinic label="Clinic"/> })}</div>
                <span class="muted small">"Times are in clinic time (Asia/Kolkata)."</span>
                <button class="btn primary" disabled=move || busy.get() || week.get().is_none() on:click=move |_| {
                    let body = json!({"sessions": week.get_untracked().unwrap_or_default()});
                    let did = did.clone();
                    saved.set(false);
                    save(format!("/admin/doctors/{did}/hours/{}", clinic.get_untracked()), body, busy, error, move |d| {
                        if let Ok(w) = serde_json::from_value::<Vec<Session>>(d) { week.set(Some(w)); }
                        edit.set(None);
                        saved.set(true);
                    })
                }>"Save hours"</button>
            </div>
            <ErrorNote error=error/>
            {move || saved.get().then(|| view! { <p class="section note ok" role="status">"Saved"</p> })}
            {move || match week.get() {
                None => loading(),
                Some(w) => view! {
                    <div class="list week">
                        {(1..=7i64).map(|day| {
                            let today: Vec<(usize, Session)> = w.iter().cloned().enumerate().filter(|(_, s)| s.weekday == day).collect();
                            view! {
                                <div class="li wday">
                                    <strong class="wname">{DAYS[(day - 1) as usize]}</strong>
                                    <div class="grow wsessions">
                                        {if today.is_empty() { view! { <span class="muted">"Off"</span> }.into_any() } else {
                                            today.into_iter().map(|(i, s)| view! {
                                                <button class="wsession" class:on=move || edit.get() == Some(i) on:click=move |_| edit.set(Some(i))>{session_line(&s)}</button>
                                            }).collect_view().into_any()
                                        }}
                                        <button class="btn small ghost left" on:click=move |_| {
                                            week.update(|w| if let Some(w) = w {
                                                let start = if w.iter().any(|s| s.weekday == day && s.start_time.as_str() < "13:00") { ("17:00", "20:00") } else { ("09:00", "13:00") };
                                                w.push(Session { weekday: day, start_time: start.0.into(), end_time: start.1.into(), booking_mode: "slot".into(), slot_minutes: 10, max_bookings: None });
                                                edit.set(Some(w.len() - 1));
                                            });
                                            saved.set(false);
                                        }>"+ Add session"</button>
                                    </div>
                                </div>
                            }
                        }).collect_view()}
                    </div>
                    <div class="section row-end"><button class="btn small" on:click=copy_monday>"Copy Monday to Mon–Sat"</button></div>
                }.into_any(),
            }}
            {move || edit.get().and_then(|i| week.get().and_then(|w| w.get(i).cloned()).map(|s| view! { <SessionEditor i=i s=s week=week edit=edit saved=saved/> }))}
        </div>
    }
    .into_any()
}

#[component]
fn SessionEditor(i: usize, s: Session, week: RwSignal<Option<Vec<Session>>>, edit: RwSignal<Option<usize>>, saved: RwSignal<bool>) -> impl IntoView {
    let set = move |f: Box<dyn Fn(&mut Session)>| {
        week.update(|w| {
            if let Some(x) = w.as_mut().and_then(|w| w.get_mut(i)) {
                f(x);
            }
        });
        saved.set(false);
    };
    let first = StoredValue::new(s);
    let get = move || week.with(|w| w.as_ref().and_then(|w| w.get(i).cloned())).unwrap_or_else(|| first.get_value());
    let num = |v: &str| v.trim().parse::<i64>().ok();
    view! {
        <div class="section editor">
            <span class="section-title">{move || format!("Editing {} session", DAYS[(get().weekday - 1).clamp(0, 6) as usize])}</span>
            <div class="fields">
                <div class="field"><label for="ses-from">"From"</label>
                    <input id="ses-from" class="input" type="time" prop:value=move || get().start_time on:change=move |ev| { let v = event_target_value(&ev); set(Box::new(move |s| s.start_time = v.clone())) }/></div>
                <div class="field"><label for="ses-to">"To"</label>
                    <input id="ses-to" class="input" type="time" prop:value=move || get().end_time on:change=move |ev| { let v = event_target_value(&ev); set(Box::new(move |s| s.end_time = v.clone())) }/></div>
                <div class="field"><label for="ses-mode">"Booking"</label>
                    <select id="ses-mode" class="input" on:change=move |ev| { let v = event_target_value(&ev); set(Box::new(move |s| s.booking_mode = v.clone())) }>
                        <option value="slot" selected=move || get().booking_mode == "slot">"Time slots"</option>
                        <option value="token" selected=move || get().booking_mode == "token">"Token"</option>
                    </select></div>
                {move || (get().booking_mode == "token").then(|| view! {
                    <div class="field"><label for="ses-max">"Max tokens"</label>
                        <input id="ses-max" class="input" type="number" min="1" prop:value=move || get().max_bookings.map(|m| m.to_string()).unwrap_or_default()
                            on:change=move |ev| { let v = num(&event_target_value(&ev)); set(Box::new(move |s| s.max_bookings = v)) }/></div>
                })}
                <div class="field"><label for="ses-min">{move || if get().booking_mode == "token" { "Min / patient" } else { "Min / slot" }}</label>
                    <input id="ses-min" class="input" type="number" min="1" prop:value=move || get().slot_minutes.to_string()
                        on:change=move |ev| { if let Some(v) = num(&event_target_value(&ev)) { set(Box::new(move |s| s.slot_minutes = v)) } }/></div>
            </div>
            <p class="muted small">"Token sessions: patients pick Morning or Evening, not a time. Each booking gets the next token (M1, M2… before noon, E1, E2… after)."</p>
            <div class="row-end">
                <button class="btn small ghost" on:click=move |_| { week.update(|w| if let Some(w) = w && i < w.len() { w.remove(i); }); edit.set(None); saved.set(false); }>"Remove session"</button>
                <button class="btn small" on:click=move |_| edit.set(None)>"Done"</button>
            </div>
        </div>
    }
}

// ---------------------------------------------------------------- time off

#[component]
fn TimeOffTab(d: Doctor, time_off: Vec<TimeOff>, requests: Vec<Request>, reload: Callback<()>) -> impl IntoView {
    let adding = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let did = d.id.clone();
    let waiting: Vec<Request> = requests.iter().filter(|r| r.status == "pending").cloned().collect();
    let clinics: Vec<(String, String)> = d.clinics.iter().map(|c| (c.clinic_id.clone(), c.clinic_name.clone())).collect();
    view! {
        <div class="panel">
            <div class="section spread">
                <span class="muted grow">"Leave and blocked time remove slots; extra sessions add them."</span>
                <button class="btn small" on:click=move |_| adding.set(true)><Icon name="plus"/>"Add time off"</button>
            </div>
            <ErrorNote error=error/>
            {(!waiting.is_empty()).then(|| view! {
                <div class="section"><span class="section-title">"Requests"</span></div>
                <div class="list">{waiting.into_iter().map(|r| view! {
                    <div class="li"><span class="grow"><strong>{period(&r.kind, &r.starts_at, &r.ends_at)}</strong>
                        <div class="sub">{format!("{}, Asked {}", r.clinic_name.clone().unwrap_or_else(|| "All clinics".into()), ago_text(r.created_at))}</div></span>
                        <Badge tone="warn">"Waiting for approval"</Badge>
                        <ReviewButton r=r on_done=reload/>
                    </div>
                }).collect_view()}</div>
            })}
            <div class="section"><span class="section-title">"Coming up"</span></div>
            {if time_off.is_empty() {
                view! { <p class="section muted">"No time off or extra sessions coming up."</p> }.into_any()
            } else {
                view! { <div class="list">{time_off.into_iter().map(|t| {
                    let (did, tid) = (did.clone(), t.id.clone());
                    view! {
                        <div class="li"><span class="grow"><strong>{period(&t.kind, &t.starts_at, &t.ends_at)}</strong>
                            <div class="sub">{format!("{}{}", t.clinic_name.clone().unwrap_or_else(|| "All clinics".into()), t.reason.clone().map(|r| format!(", {r}")).unwrap_or_default())}</div></span>
                            <button class="btn small ghost" on:click=move |_| {
                                let busy = RwSignal::new(false);
                                save(format!("/admin/doctors/{did}/time-off/{tid}/remove"), json!({}), busy, error, move |_| reload.run(()));
                            }>"Remove"</button>
                        </div>
                    }
                }).collect_view()}</div> }.into_any()
            }}
        </div>
        {move || adding.get().then(|| view! {
            <TimeOffSheet path=format!("/admin/doctors/{}/time-off", d.id) clinics=clinics.clone() own=false on_close=Callback::new(move |changed: bool| { adding.set(false); if changed { reload.run(()); } })/>
        })}
    }
}

/// Add time off (admins: leave, blocked, extra) or ask for it (the doctor: leave or blocked).
#[component]
fn TimeOffSheet(path: String, clinics: Vec<(String, String)>, own: bool, on_close: Callback<bool>) -> impl IntoView {
    let form = RwSignal::new(json!({"type": "leave", "clinic_id": "", "from_date": "", "to_date": "", "from_time": "09:00", "to_time": "13:00"}));
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let mut kinds = vec![("leave", "Leave (whole days)"), ("blocked", "Blocked time")];
    if !own {
        kinds.push(("extra", "Extra session"));
    }
    let mut clinic_opts = vec![(String::new(), "All clinics".to_owned())];
    clinic_opts.extend(clinics);
    view! {
        <Sheet title=if own { "Request time off" } else { "Add time off" } on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <div>
                    {select("Type", form, "type", opts(&kinds))}
                    {select("Clinic", form, "clinic_id", clinic_opts)}
                    <div class="set-two">
                        {text_with("From", form, "from_date", "date", "", Signal::derive(|| false))}
                        {text_with("To", form, "to_date", "date", "", Signal::derive(|| false))}
                    </div>
                    {move || (get_str(form, "type") != "leave").then(|| view! {
                        <div class="set-two">
                            {text_with("From time", form, "from_time", "time", "", Signal::derive(|| false))}
                            {text_with("To time", form, "to_time", "time", "", Signal::derive(|| false))}
                        </div>
                    })}
                    {text_with("Reason", form, "reason", "text", if own { "Only you and doctor managers see the reason." } else { "" }, Signal::derive(|| false))}
                    {own.then(|| view! { <p class="muted small">"The front desk reviews your request. Your slots stay open until it is approved."</p> })}
                    <ErrorNote error=error/>
                </div>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(false)>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=move |_| {
                    let mut body = form.get_untracked();
                    if body["clinic_id"] == json!("") {
                        body["clinic_id"] = Value::Null;
                    }
                    save(path.clone(), body, busy, error, move |_| on_close.run(true))
                }>{if own { "Send request" } else { "Add" }}</button>
            </div>
        </Sheet>
    }
}

#[component]
fn ReviewButton(r: Request, on_done: Callback<()>) -> impl IntoView {
    let open = RwSignal::new(false);
    view! {
        <button class="btn small" on:click=move |_| open.set(true)>"Review"</button>
        {move || open.get().then(|| view! { <ReviewSheet r=r.clone() on_close=Callback::new(move |changed: bool| { open.set(false); if changed { on_done.run(()); } })/> })}
    }
}

#[component]
fn ReviewSheet(r: Request, on_close: Callback<bool>) -> impl IntoView {
    let form = RwSignal::new(json!({"note": ""}));
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let id = r.id.clone();
    let id2 = r.id.clone();
    view! {
        <Sheet title="Time off request" on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                <div>
                    <p>{format!("{} asks for", r.doctor_name)}</p>
                    <p><strong>{format!("{}, {}", period(&r.kind, &r.starts_at, &r.ends_at), r.clinic_name.clone().unwrap_or_else(|| "All clinics".into()))}</strong></p>
                    {r.reason.clone().map(|x| view! { <p class="muted">{format!("Reason: {x}")}</p> })}
                </div>
                <div>
                    <span class="label">"Bookings in this period"</span>
                    <p class="muted small">"No bookings fall in this period. (Bookings come with the next step; approving will then list them so you can move or cancel them.)"</p>
                    <p class="muted small">"Approving removes the doctor's slots in this period."</p>
                </div>
                <div>
                    {text_with("Note to the doctor", form, "note", "text", "Optional — e.g. please arrange cover", Signal::derive(|| false))}
                    <ErrorNote error=error/>
                </div>
            </div>
            <div class="sheet-foot">
                <button class="btn" disabled=move || busy.get() on:click=move |_| save(format!("/admin/doctors/requests/{id}/decide"), json!({"approve": false, "note": get_str(form, "note")}), busy, error, move |_| on_close.run(true))>"Decline"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=move |_| save(format!("/admin/doctors/requests/{id2}/decide"), json!({"approve": true, "note": get_str(form, "note")}), busy, error, move |_| on_close.run(true))>"Approve"</button>
            </div>
        </Sheet>
    }
}

// ---------------------------------------------------------------- My time off (the doctor)

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Me {
    name: String,
    clinics: Vec<DoctorClinic>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Mine {
    doctor: Option<Me>,
    requests: Vec<Request>,
}

#[component]
pub fn MyTimeOff() -> impl IntoView {
    let mine = RwSignal::new(None::<Mine>);
    let error = RwSignal::new(None::<String>);
    let asking = RwSignal::new(false);
    let reload = move || super::settings::load("/my/time-off", mine, error);
    reload();
    view! {
        <div class="page">
            <ErrorNote error=error/>
            {move || match mine.get() {
                None => loading(),
                Some(Mine { doctor: None, .. }) => view! { <div class="panel"><Empty title="Your login is not linked to a doctor" hint="Ask an admin to link it under Settings › Doctors › Edit doctor."/></div> }.into_any(),
                Some(Mine { doctor: Some(me), requests }) => {
                    let clinics: Vec<(String, String)> = me.clinics.iter().map(|c| (c.clinic_id.clone(), c.clinic_name.clone())).collect();
                    view! {
                        <div class="toolbar">
                            <p class="muted grow">{format!("{} — ask the front desk for leave or blocked time.", me.name)}</p>
                            <button class="btn primary" on:click=move |_| asking.set(true)><Icon name="plus"/>"Request time off"</button>
                        </div>
                        <div class="panel">
                            {if requests.is_empty() {
                                view! { <Empty title="No requests yet" hint="Your requests and their answers show here."/> }.into_any()
                            } else {
                                view! { <div class="list">{requests.into_iter().map(|r| {
                                    let (tone, label) = status_badge(&r.status);
                                    let rid = r.id.clone();
                                    let sub = match (&r.status[..], &r.decided_by_name) {
                                        ("approved", Some(n)) => format!("Approved by {n}{}", r.decision_note.clone().map(|x| format!(" — {x}")).unwrap_or_default()),
                                        ("rejected", Some(n)) => format!("Declined by {n}{}", r.decision_note.clone().map(|x| format!(" — {x}")).unwrap_or_default()),
                                        _ => format!("{}, Asked {}", r.clinic_name.clone().unwrap_or_else(|| "All clinics".into()), ago_text(r.created_at)),
                                    };
                                    view! {
                                        <div class="li"><span class="grow"><strong>{period(&r.kind, &r.starts_at, &r.ends_at)}</strong><div class="sub">{sub}</div></span>
                                            <Badge tone=tone>{label}</Badge>
                                            {(r.status == "pending").then(|| view! { <button class="btn small ghost" on:click=move |_| {
                                                let busy = RwSignal::new(false);
                                                save(format!("/my/time-off/{rid}/withdraw"), json!({}), busy, error, move |_| reload());
                                            }>"Withdraw"</button> })}
                                        </div>
                                    }
                                }).collect_view()}</div> }.into_any()
                            }}
                        </div>
                        {move || asking.get().then(|| view! {
                            <TimeOffSheet path="/my/time-off".into() clinics=clinics.clone() own=true on_close=Callback::new(move |changed: bool| { asking.set(false); if changed { reload(); } })/>
                        })}
                    }.into_any()
                }
            }}
            <super::leave::MySlips/>
        </div>
    }
}
