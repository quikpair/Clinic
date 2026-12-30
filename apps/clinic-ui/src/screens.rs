//! Paired devices (mock-up docs/mockups/queue-tv-kiosk.html, screens 3–4): the waiting-room TV at `/tv` (tokens
//! only, never names; a newly called token flashes and chimes) and the check-in kiosk at `/kiosk` (phone number,
//! 6-digit code, pick today's booking, token and waiting time). Each is paired once with a code from
//! Settings › TVs and kiosks, like the attendance screen at `/attendance` (a name, a PIN, Check in or Check out); the key is kept in this browser.

use crate::api;
use crate::pages::bookings::time_text;
use crate::pages::queue::doctor_status_text;
use clinicflow_ui_kit::{CSS, ErrorNote, Logo, rs};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Tv,
    Kiosk,
    Attendance,
}

impl Kind {
    pub fn at(path: &str) -> Option<Kind> {
        match path {
            "/tv" => Some(Kind::Tv),
            "/kiosk" => Some(Kind::Kiosk),
            "/attendance" => Some(Kind::Attendance),
            _ => None,
        }
    }
    fn word(self) -> &'static str {
        match self {
            Kind::Tv => "TV",
            Kind::Kiosk => "kiosk",
            Kind::Attendance => "attendance screen",
        }
    }
}

#[component]
pub fn Screen(kind: Kind) -> impl IntoView {
    let paired = RwSignal::new(api::device_key().is_some());
    let unpair = Callback::new(move |_| {
        api::set_device_key(None);
        paired.set(false);
    });
    view! {
        <style>{CSS}</style>
        {move || match (paired.get(), kind) {
            (false, _) => view! { <Pair kind=kind on_paired=Callback::new(move |_| paired.set(true))/> }.into_any(),
            (true, Kind::Tv) => view! { <Tv on_unpaired=unpair/> }.into_any(),
            (true, Kind::Kiosk) => view! { <Kiosk on_unpaired=unpair/> }.into_any(),
            (true, Kind::Attendance) => view! { <Attendance on_unpaired=unpair/> }.into_any(),
        }}
    }
}

#[derive(Deserialize)]
struct Paired {
    key: String,
}

#[component]
fn Pair(kind: Kind, on_paired: Callback<()>) -> impl IntoView {
    let company = RwSignal::new(String::new());
    let code = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let err = RwSignal::new(None::<String>);
    let pair = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        busy.set(true);
        err.set(None);
        let body = json!({"company": company.get_untracked().trim(), "code": code.get_untracked().trim()});
        spawn_local(async move {
            match api::post::<Paired>("/devices/pair", body).await {
                Ok(p) => {
                    api::set_device_key(Some(&p.key));
                    on_paired.run(());
                }
                Err(e) => err.set(Some(e)),
            }
            busy.set(false);
        });
    };
    view! {
        <main class="public">
            <header class="public-head"><Logo/><h1>{format!("Pair this {}", kind.word())}</h1></header>
            <form class="panel section" on:submit=pair>
                <p class="muted">"In ClinicFlow, an admin opens Settings › TVs and kiosks and adds this " {kind.word()} ". Type what it shows."</p>
                <ErrorNote error=err/>
                <div class="field">
                    <label for="pair-company">"Clinic account"</label>
                    <input id="pair-company" class="input" autocomplete="off" autocapitalize="none" prop:value=move || company.get() on:input=move |ev| company.set(event_target_value(&ev))/>
                </div>
                <div class="field">
                    <label for="pair-code">"Code"</label>
                    <input id="pair-code" class="input otp-input" inputmode="numeric" maxlength="6" autocomplete="one-time-code" prop:value=move || code.get() on:input=move |ev| code.set(event_target_value(&ev))/>
                </div>
                <button class="btn primary" type="submit" disabled=move || busy.get() || code.get().trim().len() != 6 || company.get().trim().is_empty()>"Pair"</button>
            </form>
        </main>
    }
}

// ---------------------------------------------------------------- TV

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Column {
    doctor_name: String,
    #[serde(default)]
    room: Option<String>,
    doctor_status: String,
    #[serde(default)]
    delay_minutes: Option<i64>,
    #[serde(default)]
    status_note: Option<String>,
    #[serde(default)]
    now: Option<String>,
    #[serde(default)]
    called_at: Option<i64>,
    next: Vec<String>,
    waiting: usize,
}

#[derive(Clone, Debug, Deserialize)]
struct TvData {
    clinic: String,
    columns: Vec<Column>,
    #[serde(default)]
    ticker: Option<String>,
}

/// A short two-note tone when a token is called (no music).
fn chime() {
    let Ok(ctx) = web_sys::AudioContext::new() else { return };
    let t = ctx.current_time();
    for (i, hz) in [880.0_f32, 660.0].into_iter().enumerate() {
        let (Ok(osc), Ok(gain)) = (ctx.create_oscillator(), ctx.create_gain()) else { return };
        osc.frequency().set_value(hz);
        let start = t + i as f64 * 0.35;
        gain.gain().set_value(0.0);
        let _ = gain.gain().linear_ramp_to_value_at_time(0.25, start + 0.02);
        let _ = gain.gain().linear_ramp_to_value_at_time(0.0, start + 0.32);
        let _ = osc.connect_with_audio_node(&gain).and_then(|_| gain.connect_with_audio_node(&ctx.destination()));
        let _ = osc.start_with_when(start);
        let _ = osc.stop_with_when(start + 0.34);
    }
}

#[component]
fn Tv(on_unpaired: Callback<()>) -> impl IntoView {
    let data = RwSignal::new(None::<TvData>);
    let offline = RwSignal::new(false);
    // Doctor → when their current token was last called; a change flashes that column.
    let seen = StoredValue::new(HashMap::<String, i64>::new());
    let flash = RwSignal::new(Vec::<String>::new());
    let first = StoredValue::new(true);
    let load = move || {
        spawn_local(async move {
            match api::device_get::<TvData>("/device/tv").await {
                Ok(d) => {
                    offline.set(false);
                    let mut fresh = Vec::new();
                    seen.update_value(|s| {
                        for c in &d.columns {
                            if let Some(at) = c.called_at
                                && s.insert(c.doctor_name.clone(), at) != Some(at)
                            {
                                fresh.push(c.doctor_name.clone());
                            }
                        }
                    });
                    if !fresh.is_empty() && !first.get_value() {
                        chime();
                        flash.set(fresh);
                        set_timeout(move || flash.set(vec![]), std::time::Duration::from_secs(6));
                    }
                    first.set_value(false);
                    data.set(Some(d));
                }
                Err(e) if e == api::UNPAIRED => on_unpaired.run(()),
                Err(_) => offline.set(true),
            }
        })
    };
    load();
    crate::live::listen(true);
    crate::live::refresh(&["queue_tokens", "queues", "encounters", "practitioners"], 30, load);
    view! {
        <main class="tv">
            <header class="tv-head">
                <strong>{move || data.get().map(|d| d.clinic).unwrap_or_default()}</strong>
                <span>{move || if offline.get() { "Reconnecting…" } else { "Please wait for your token" }}</span>
            </header>
            <div class="tv-cols">
                {move || data.get().map(|d| {
                    if d.columns.is_empty() {
                        return view! { <p class="tv-empty">"No tokens yet today"</p> }.into_any();
                    }
                    d.columns.into_iter().map(|c| {
                        let (_, status) = doctor_status_text(&c.doctor_status, c.delay_minutes, c.status_note.as_deref());
                        let name = c.doctor_name.clone();
                        view! {
                            <section class="tv-col" class:flash=move || flash.with(|f| f.contains(&name))>
                                <h2>{c.doctor_name.clone()}</h2>
                                <p class="tv-st">{c.room.clone().map(|r| format!("{r}, ")).unwrap_or_default()}{status}</p>
                                <p class="tv-now">{c.now.clone().unwrap_or_else(|| "—".into())}</p>
                                <p class="tv-next">{if c.next.is_empty() { "No one waiting".to_owned() } else { format!("Next: {}", c.next.join(", ")) }}</p>
                                {(c.waiting > c.next.len()).then(|| view! { <p class="tv-st">{format!("{} waiting", c.waiting)}</p> })}
                            </section>
                        }
                    }).collect_view().into_any()
                })}
            </div>
            // Kept apart from the tokens, so a call does not start the text again.
            {
                let line = Memo::new(move |_| data.with(|d| d.as_ref().and_then(|d| d.ticker.clone())));
                move || line.get().map(|t| {
                    let secs = 14 + t.chars().count() / 6;
                    view! { <p class="tv-run"><span style=format!("animation-duration:{secs}s")>{t}</span></p> }
                })
            }
        </main>
    }
}

// ---------------------------------------------------------------- kiosk

#[derive(Clone, Debug, Deserialize)]
struct KioskInfo {
    clinic: String,
    #[serde(default)]
    rules: Rules,
}

/// Settings › Devices, for this kiosk.
#[derive(Clone, Debug, Default, Deserialize)]
struct Rules {
    walk_ins: bool,
    register: bool,
    slips: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Someone {
    id: String,
    name: String,
    age: Option<i64>,
    gender: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Doctor {
    id: String,
    name: String,
    speciality: Option<String>,
    fee: Option<i64>,
    waiting: usize,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Booking {
    id: String,
    patient_name: String,
    doctor_name: String,
    starts_at: String,
    #[serde(default)]
    token: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct Verified {
    ticket: String,
    bookings: Vec<Booking>,
    #[serde(default)]
    people: Vec<Someone>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Place {
    token: String,
    doctor_name: String,
    #[serde(default)]
    room: Option<String>,
    ahead: i64,
    wait_minutes: i64,
}

#[derive(Clone, Debug, Deserialize)]
struct CheckedIn {
    #[serde(default)]
    place: Option<Place>,
    #[serde(default)]
    pay_first: bool,
}

#[derive(Clone, PartialEq)]
enum Step {
    Welcome,
    Phone,
    Code,
    Pick,
    /// Walk-in: who the visit is for, someone new, and the doctor.
    Who,
    New,
    Doctor,
    Done(Option<Place>),
}

#[derive(Deserialize)]
struct Sent {
    #[serde(default)]
    test_code: Option<String>,
}

#[component]
fn Keypad(value: RwSignal<String>, max: usize) -> impl IntoView {
    let press = move |k: &'static str| {
        value.update(|v| match k {
            "⌫" => {
                v.pop();
            }
            d if v.len() < max => v.push_str(d),
            _ => {}
        })
    };
    view! {
        <div class="keypad" role="group" aria-label="Number keys">
            {["1", "2", "3", "4", "5", "6", "7", "8", "9", "", "0", "⌫"].into_iter().map(|k| {
                if k.is_empty() {
                    view! { <span></span> }.into_any()
                } else {
                    view! { <button type="button" class="key" aria-label=if k == "⌫" { "Delete" } else { k } on:click=move |_| press(k)>{k}</button> }.into_any()
                }
            }).collect_view()}
        </div>
    }
}

#[component]
fn Kiosk(on_unpaired: Callback<()>) -> impl IntoView {
    let info = RwSignal::new(None::<KioskInfo>);
    let step = RwSignal::new(Step::Phone);
    let phone = RwSignal::new(String::new());
    let code = RwSignal::new(String::new());
    let test_code = RwSignal::new(None::<String>);
    let verified = RwSignal::new(None::<Verified>);
    let pick = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let err = RwSignal::new(None::<String>);
    let walk_in = RwSignal::new(false);
    // Empty: someone new.
    let person = RwSignal::new(None::<String>);
    let new = RwSignal::new((String::new(), String::new(), String::new()));
    let doctors = RwSignal::new(None::<Vec<Doctor>>);
    let doctor = RwSignal::new(String::new());
    let first = move || if info.with_untracked(|i| i.as_ref().is_some_and(|i| i.rules.walk_ins)) { Step::Welcome } else { Step::Phone };
    let fail = move |e: String| {
        if e == api::UNPAIRED {
            on_unpaired.run(());
        } else {
            err.set(Some(e));
        }
    };
    let restart = move || {
        step.set(first());
        walk_in.set(false);
        person.set(None);
        new.set(Default::default());
        doctors.set(None);
        doctor.set(String::new());
        phone.set(String::new());
        code.set(String::new());
        test_code.set(None);
        verified.set(None);
        pick.set(String::new());
        err.set(None);
    };
    // Asked again every minute, so a change in Settings reaches the kiosk; only at the start screen, never mid-way.
    let learn = move || {
        spawn_local(async move {
            match api::device_get::<KioskInfo>("/device/kiosk").await {
                Ok(i) => {
                    let idle = step.get_untracked() == first() && phone.with_untracked(String::is_empty);
                    info.set(Some(i));
                    if idle && step.get_untracked() != first() {
                        step.set(first());
                    }
                }
                Err(e) if e == api::UNPAIRED => fail(e),
                Err(e) if info.with_untracked(Option::is_none) => fail(e),
                Err(_) => {}
            }
        });
    };
    learn();
    let again = set_interval_with_handle(learn, std::time::Duration::from_secs(60)).ok();
    on_cleanup(move || {
        if let Some(t) = again {
            t.clear();
        }
    });
    // Counts the steps shown, so an old timer never ends a newer step.
    let turn = StoredValue::new(0_u32);
    // Back to the start 60 seconds after the last step, or after 2 idle minutes anywhere.
    Effect::new(move |_| {
        let s = step.get();
        let wait = if matches!(s, Step::Done(_)) { 60 } else { 120 };
        turn.update_value(|t| *t += 1);
        let mine = turn.get_value();
        if s != first() {
            set_timeout(
                move || {
                    if turn.try_get_value() == Some(mine) {
                        restart()
                    }
                },
                std::time::Duration::from_secs(wait),
            );
        }
    });
    let send = move |_| {
        busy.set(true);
        err.set(None);
        spawn_local(async move {
            match api::device_post::<Sent>("/device/kiosk/otp", json!({"phone": phone.get_untracked()})).await {
                Ok(s) => {
                    test_code.set(s.test_code);
                    step.set(Step::Code);
                }
                Err(e) => fail(e),
            }
            busy.set(false);
        });
    };
    let verify = move |_| {
        busy.set(true);
        err.set(None);
        spawn_local(async move {
            match api::device_post::<Verified>("/device/kiosk/verify", json!({"phone": phone.get_untracked(), "code": code.get_untracked()})).await {
                Ok(v) => {
                    pick.set(v.bookings.first().map(|b| b.id.clone()).unwrap_or_default());
                    // Someone who booked and pressed "no booking" still gets their booking.
                    if walk_in.get_untracked() && v.bookings.is_empty() {
                        person.set(v.people.first().map(|p| p.id.clone()));
                        step.set(Step::Who);
                    } else {
                        step.set(Step::Pick);
                    }
                    verified.set(Some(v));
                }
                Err(e) => fail(e),
            }
            busy.set(false);
        });
    };
    let check_in = move |_| {
        let Some(v) = verified.get_untracked() else { return };
        busy.set(true);
        err.set(None);
        spawn_local(async move {
            match api::device_post::<CheckedIn>("/device/kiosk/check-in", json!({"ticket": v.ticket, "appointment_id": pick.get_untracked()})).await {
                Ok(c) if c.pay_first => step.set(Step::Done(None)),
                Ok(c) => step.set(Step::Done(c.place)),
                Err(e) if e == api::CODE_EXPIRED => restart(),
                Err(e) => fail(e),
            }
            busy.set(false);
        });
    };
    let ask_doctor = move |_| {
        err.set(None);
        step.set(Step::Doctor);
        spawn_local(async move {
            match api::device_get::<api::Data<Vec<Doctor>>>("/device/kiosk/doctors").await {
                Ok(d) => {
                    if d.data.len() == 1 {
                        doctor.set(d.data[0].id.clone());
                    }
                    doctors.set(Some(d.data));
                }
                Err(e) => fail(e),
            }
        });
    };
    let take_token = move |_| {
        let Some(v) = verified.get_untracked() else { return };
        let (name, age, gender) = new.get_untracked();
        busy.set(true);
        err.set(None);
        let body = json!({
            "ticket": v.ticket, "practitioner_id": doctor.get_untracked(), "patient_id": person.get_untracked().filter(|p| !p.is_empty()),
            "name": name, "age": age.trim().parse::<i64>().ok(), "gender": Some(gender).filter(|g| !g.is_empty()),
        });
        spawn_local(async move {
            match api::device_post::<CheckedIn>("/device/kiosk/walk-in", body).await {
                Ok(c) if c.pay_first => step.set(Step::Done(None)),
                Ok(c) => step.set(Step::Done(c.place)),
                Err(e) if e == api::CODE_EXPIRED => restart(),
                Err(e) => fail(e),
            }
            busy.set(false);
        });
    };
    let new_ok = move || new.with(|(n, a, g)| n.trim().chars().count() >= 2 && a.trim().parse::<i64>().is_ok_and(|a| (0..=120).contains(&a)) && !g.is_empty());
    let slips = move || info.with(|i| i.as_ref().is_some_and(|i| i.rules.slips));
    let clinic = move || info.with(|i| i.as_ref().map(|i| i.clinic.clone()).unwrap_or_default());
    view! {
        <main class="public kiosk">
            <header class="public-head"><Logo/><h1>{move || info.get().map(|i| format!("Welcome to {}", i.clinic)).unwrap_or_else(|| "Welcome".into())}</h1></header>
            <ErrorNote error=err/>
            {move || match step.get() {
                Step::Welcome => view! {
                    <section class="panel section">
                        <button class="btn primary kiosk-big" on:click=move |_| { walk_in.set(false); step.set(Step::Phone); }>"I have a booking"</button>
                        <button class="btn kiosk-big" on:click=move |_| { walk_in.set(true); step.set(Step::Phone); }>"I have no booking"</button>
                        <p class="muted">"Then your mobile number and the code we send you."</p>
                    </section>
                }.into_any(),
                Step::Who => {
                    let v = verified.get().map(|v| v.people).unwrap_or_default();
                    let register = info.with_untracked(|i| i.as_ref().is_some_and(|i| i.rules.register));
                    if v.is_empty() && !register {
                        return view! {
                            <section class="panel section">
                                <h2>"This number is not registered yet"</h2>
                                <p>"Please see the front desk."</p>
                                <button class="btn primary" on:click=move |_| restart()>"Done"</button>
                            </section>
                        }.into_any();
                    }
                    let mut rows: Vec<(String, String, String)> = v.into_iter().map(|p| {
                        let sub = [p.age.map(|a| a.to_string()), p.gender].into_iter().flatten().collect::<Vec<_>>().join(", ");
                        (p.id, p.name, sub)
                    }).collect();
                    if register {
                        rows.push((String::new(), "Someone new".into(), "Name, age, male or female".into()));
                    }
                    view! {
                        <section class="panel section">
                            <h2>"Who is the visit for?"</h2>
                            <div class="kiosk-picks" role="radiogroup" aria-label="Who is the visit for?">{rows.into_iter().map(|(id, name, sub)| {
                                let (a, b) = (id.clone(), id.clone());
                                view! { <button class="place" role="radio" class:on=move || person.get().as_ref() == Some(&a) aria-checked=move || (person.get().as_ref() == Some(&b)).to_string()
                                    on:click=move |_| person.set(Some(id.clone()))><span><strong>{name}</strong><span class="muted">{sub}</span></span></button> }
                            }).collect_view()}</div>
                            <div class="toolbar">
                                <button class="btn" on:click=move |_| restart()>"Start again"</button>
                                <button class="btn primary" disabled=move || person.get().is_none()
                                    on:click=move |ev| if person.get_untracked().is_some_and(|p| p.is_empty()) { step.set(Step::New) } else { ask_doctor(ev) }>"Next"</button>
                            </div>
                        </section>
                    }.into_any()
                }
                Step::New => view! {
                    <section class="panel section">
                        <h2>"Someone new"</h2>
                        <label class="field"><span>"Full name"</span><input class="input" autocomplete="off" maxlength="100" prop:value=move || new.with(|n| n.0.clone()) on:input=move |ev| new.update(|n| n.0 = event_target_value(&ev))/></label>
                        <label class="field"><span>"Age in years"</span><input class="input" autocomplete="off" inputmode="numeric" maxlength="3" prop:value=move || new.with(|n| n.1.clone()) on:input=move |ev| new.update(|n| n.1 = event_target_value(&ev))/></label>
                        <div class="kiosk-two" role="radiogroup" aria-label="Male or female">{[("male", "Male"), ("female", "Female")].map(|(k, t)| view! {
                            <button class="place" role="radio" class:on=move || new.with(|n| n.2 == k) aria-checked=move || new.with(|n| n.2 == k).to_string() on:click=move |_| new.update(|n| n.2 = k.into())><span><strong>{t}</strong></span></button>
                        }).collect_view()}</div>
                        <div class="toolbar">
                            <button class="btn" on:click=move |_| step.set(Step::Who)>"Back"</button>
                            <button class="btn primary" disabled=move || !new_ok() on:click=ask_doctor>"Next"</button>
                        </div>
                    </section>
                }.into_any(),
                Step::Doctor => view! {
                    <section class="panel section">
                        <h2>"Which doctor?"</h2>
                        {move || match doctors.get() {
                            None => view! { <p class="muted">"Loading…"</p> }.into_any(),
                            Some(v) if v.is_empty() => view! { <p>"No doctor is taking patients now. Please see the front desk."</p> }.into_any(),
                            Some(v) => view! { <div class="kiosk-picks" role="radiogroup" aria-label="Which doctor?">{v.into_iter().map(|d| {
                                let (id, a, b) = (d.id.clone(), d.id.clone(), d.id.clone());
                                let sub = [d.speciality, d.fee.filter(|f| *f > 0).map(|f| rs(f).trim_end_matches(".00").to_owned()), Some(if d.waiting == 0 { "nobody waiting".into() } else { format!("{} waiting", d.waiting) })];
                                view! { <button class="place" role="radio" class:on=move || doctor.get() == a aria-checked=move || (doctor.get() == b).to_string() on:click=move |_| doctor.set(id.clone())>
                                    <span><strong>{d.name}</strong><span class="muted">{sub.into_iter().flatten().collect::<Vec<_>>().join(", ")}</span></span></button> }
                            }).collect_view()}</div> }.into_any(),
                        }}
                        <div class="toolbar">
                            <button class="btn" on:click=move |_| restart()>"Start again"</button>
                            <button class="btn primary" disabled=move || busy.get() || doctor.get().is_empty() on:click=take_token>"Get my token"</button>
                        </div>
                    </section>
                }.into_any(),
                Step::Phone => view! {
                    <section class="panel section">
                        <h2>{if walk_in.get_untracked() { "Your mobile number" } else { "Check in for today's appointment" }}</h2>
                        <p class="kiosk-value mono" class:empty=move || phone.get().is_empty()>{move || if phone.get().is_empty() { "Your mobile number".to_owned() } else { phone.get() }}</p>
                        <Keypad value=phone max=10/>
                        <button class="btn primary" disabled=move || busy.get() || phone.get().len() != 10 on:click=send>"Send code"</button>
                        {(first() == Step::Welcome).then(|| view! { <button class="btn" on:click=move |_| restart()>"Back"</button> })}
                    </section>
                }.into_any(),
                Step::Code => view! {
                    <section class="panel section">
                        <h2>"Type the 6-digit code"</h2>
                        <p class="muted">{move || format!("Sent to {}", phone.get())}</p>
                        {move || test_code.get().map(|c| view! { <p class="note">{format!("Test setup: the code is {c}")}</p> })}
                        <p class="kiosk-value mono">{move || if code.get().is_empty() { "––––––".to_owned() } else { code.get() }}</p>
                        <Keypad value=code max=6/>
                        <div class="toolbar">
                            <button class="btn" on:click=move |_| restart()>"Start again"</button>
                            <button class="btn primary" disabled=move || busy.get() || code.get().len() != 6 on:click=verify>"Next"</button>
                        </div>
                    </section>
                }.into_any(),
                Step::Pick => {
                    let list = verified.get().map(|v| v.bookings).unwrap_or_default();
                    if list.is_empty() {
                        return view! {
                            <section class="panel section">
                                <h2>"No booking today on this number"</h2>
                                <p>"Please see the front desk."</p>
                                <button class="btn primary" on:click=move |_| restart()>"Done"</button>
                            </section>
                        }.into_any();
                    }
                    view! {
                        <section class="panel section">
                            <h2>"Your appointments today"</h2>
                            <div role="radiogroup" class="list">
                                {list.into_iter().map(|b| {
                                    let (id, id2) = (b.id.clone(), b.id.clone());
                                    let when = b.token.clone().map(|t| format!("token {t}")).unwrap_or_else(|| time_text(&b.starts_at));
                                    view! {
                                        <label class="li radio" class:on=move || pick.get() == id>
                                            <input type="radio" name="booking" prop:checked=move || pick.get() == id2.clone() on:change={let id = b.id.clone(); move |_| pick.set(id.clone())}/>
                                            <span class="grow"><strong>{b.patient_name.clone()}</strong><div class="sub">{format!("{}, {when}", b.doctor_name)}</div></span>
                                        </label>
                                    }
                                }).collect_view()}
                            </div>
                            <div class="toolbar">
                                <button class="btn" on:click=move |_| restart()>"Start again"</button>
                                <button class="btn primary" disabled=move || busy.get() || pick.get().is_empty() on:click=check_in>"Check in"</button>
                            </div>
                        </section>
                    }.into_any()
                }
                Step::Done(None) => view! {
                    <section class="panel section">
                        <h2>"Please pay at the front desk"</h2>
                        <p>"Your token is given there."</p>
                        <button class="btn primary" on:click=move |_| restart()>"Done"</button>
                    </section>
                }.into_any(),
                Step::Done(Some(p)) => {
                    let slip = p.clone();
                    view! {
                    <section class="panel section">
                        <h2>{if walk_in.get_untracked() { "Your token" } else { "You're checked in" }}</h2>
                        <p class="kiosk-token mono">{p.token.clone()}</p>
                        <p>{format!("{}{}", p.doctor_name, p.room.clone().map(|r| format!(", {r}")).unwrap_or_default())}</p>
                        <p class="muted">{match p.ahead {
                            0 => "You are next.".to_owned(),
                            1 => format!("1 ahead of you, about {} min", p.wait_minutes),
                            n => format!("{n} ahead of you, about {} min", p.wait_minutes),
                        }}</p>
                        <p>"Please take a seat. Watch the TV for your token."</p>
                        {slips().then(|| view! { <button class="btn" on:click=move |_| { if let Some(w) = web_sys::window() { let _ = w.print(); } }>"Print slip"</button> })}
                        <button class="btn primary" on:click=move |_| restart()>"Done"</button>
                    </section>
                    {slips().then(|| view! {
                        <article class="rx-print rx-letter rx-slip" aria-hidden="true">
                            <style>"@page{size:80mm 90mm;margin:2mm}"</style>
                            <b>{clinic()}</b><hr/>
                            <p>"Your token"</p><h2 class="rx-token">{slip.token}</h2>
                            <p><b>{slip.doctor_name}</b>{slip.room.map(|r| view! { <br/>{r} })}</p>
                            <p>{crate::util::today_text()}", "{crate::util::clock(crate::util::now_ms())}</p>
                        </article>
                    })}
                }.into_any() }
            }}
        </main>
    }
}

// ---------------------------------------------------------------- attendance

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Worker {
    id: String,
    name: String,
    role: String,
    #[serde(default)]
    since: Option<i64>,
}

#[derive(Deserialize)]
struct Workers {
    clinic: String,
    people: Vec<Worker>,
}

#[derive(Deserialize)]
struct Pressed {
    at: i64,
}

#[derive(Clone, PartialEq)]
enum At {
    Names,
    Pin(Worker),
    Done(String),
}

/// For staff without a phone: their name, their PIN, Check in or Check out.
#[component]
fn Attendance(on_unpaired: Callback<()>) -> impl IntoView {
    let clinic = RwSignal::new(String::new());
    let people = RwSignal::new(None::<Vec<Worker>>);
    let at = RwSignal::new(At::Names);
    let pin = RwSignal::new(String::new());
    let search = RwSignal::new(String::new());
    let (busy, err) = (RwSignal::new(false), RwSignal::new(None::<String>));
    let load = move || {
        spawn_local(async move {
            match api::device_get::<Workers>("/device/attendance").await {
                Ok(w) => {
                    if people.with_untracked(|p| p.is_none()) {
                        err.set(None);
                    }
                    clinic.set(w.clinic);
                    people.set(Some(w.people));
                }
                Err(e) if e == api::UNPAIRED => on_unpaired.run(()),
                Err(e) => err.set(Some(e)),
            }
        })
    };
    load();
    set_interval(load, std::time::Duration::from_secs(60));
    // Every step moves this on, so an old timer never ends a newer step.
    let turn = StoredValue::new(0u32);
    let names = move || {
        turn.update_value(|t| *t += 1);
        pin.set(String::new());
        search.set(String::new());
        err.set(None);
        at.set(At::Names);
        load();
    };
    let back_in = move |secs: u64| {
        turn.update_value(|t| *t += 1);
        let mine = turn.get_value();
        set_timeout(
            move || {
                if turn.try_get_value() == Some(mine) {
                    names();
                }
            },
            std::time::Duration::from_secs(secs),
        );
    };
    // Someone who walks away in the middle: back to the names 30 seconds after the last key.
    Effect::new(move |_| {
        pin.track();
        if matches!(at.get(), At::Pin(_)) {
            back_in(30);
        }
    });
    let press = move |w: Worker| {
        busy.set(true);
        err.set(None);
        let what = if w.since.is_some() { "out" } else { "in" };
        let body = json!({"user_id": w.id, "pin": pin.get_untracked(), "what": what});
        spawn_local(async move {
            match api::device_post::<Pressed>("/device/attendance/press", body).await {
                Ok(p) => {
                    let done = if what == "in" { "Checked in" } else { "Checked out" };
                    at.set(At::Done(format!("{}, {} at {}", w.name, done.to_lowercase(), crate::util::clock(p.at))));
                    back_in(5);
                }
                Err(e) if e == api::UNPAIRED => on_unpaired.run(()),
                Err(e) => {
                    pin.set(String::new());
                    err.set(Some(e));
                }
            }
            busy.set(false);
        });
    };
    view! {
        <main class="public kiosk" class:wide=move || at.get() == At::Names>
            <header class="public-head"><Logo/><h1>{move || if clinic.get().is_empty() { "Attendance".to_owned() } else { format!("{} attendance", clinic.get()) }}</h1></header>
            <ErrorNote error=err/>
            {move || match at.get() {
                At::Names => view! {
                    <section class="panel section">
                        <h2>"Tap your name"</h2>
                        {move || people.with(|p| p.as_ref().is_some_and(|p| p.len() > 12)).then(|| view! {
                            <input class="input" type="search" placeholder="Find your name" aria-label="Find your name" prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))/>
                        })}
                        {move || match people.get() {
                            None => view! { <p class="muted">"Loading…"</p> }.into_any(),
                            Some(v) if v.is_empty() => view! { <p>"Nobody has a PIN yet. A manager gives one in Staff, Shifts, under the person's name."</p> }.into_any(),
                            Some(v) => {
                                let q = search.get().trim().to_lowercase();
                                view! { <div class="names">{v.into_iter().filter(|w| w.name.to_lowercase().contains(&q)).map(|w| {
                                    let sub = w.since.map(|s| format!("In since {}", crate::util::clock(s))).unwrap_or_else(|| w.role.clone());
                                    let (name, is_in) = (w.name.clone(), w.since.is_some());
                                    view! { <button class="place" class:in=is_in on:click=move |_| { err.set(None); at.set(At::Pin(w.clone())); }><span><strong>{name}</strong><span class="muted">{sub}</span></span></button> }
                                }).collect_view()}</div> }.into_any()
                            }
                        }}
                    </section>
                }.into_any(),
                At::Pin(w) => {
                    let label = if w.since.is_some() { "Check out" } else { "Check in" };
                    view! {
                        <section class="panel section">
                            <h2>{w.name.clone()}</h2>
                            <p class="kiosk-value" class:empty=move || pin.get().is_empty()>{move || if pin.get().is_empty() { "Type your PIN".to_owned() } else { "●".repeat(pin.get().len()) }}</p>
                            <Keypad value=pin max=4/>
                            <div class="toolbar">
                                <button class="btn" on:click=move |_| names()>"Back"</button>
                                <button class="btn primary" disabled=move || busy.get() || pin.get().len() != 4 on:click=move |_| press(w.clone())>{label}</button>
                            </div>
                        </section>
                    }.into_any()
                }
                At::Done(what) => view! {
                    <section class="panel section">
                        <h2>{what}</h2>
                        <button class="btn primary" on:click=move |_| names()>"Done"</button>
                    </section>
                }.into_any(),
            }}
        </main>
    }
}
