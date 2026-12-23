//! Paired devices (mock-up docs/mockups/queue-tv-kiosk.html, screens 3–4): the waiting-room TV at `/tv` (tokens
//! only, never names; a newly called token flashes and chimes) and the check-in kiosk at `/kiosk` (phone number,
//! 6-digit code, pick today's booking, token and waiting time). Each is paired once with a code from
//! Settings › TVs and kiosks; the key is kept in this browser.

use crate::api;
use crate::pages::bookings::time_text;
use crate::pages::queue::doctor_status_text;
use clinicflow_ui_kit::{CSS, ErrorNote, Logo};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Tv,
    Kiosk,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Kind::Tv => "TV",
            Kind::Kiosk => "kiosk",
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
    let tick = set_interval_with_handle(load, std::time::Duration::from_secs(4)).ok();
    on_cleanup(move || {
        if let Some(t) = tick {
            t.clear();
        }
    });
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
                                <p class="tv-st">{c.room.clone().map(|r| format!("{r} · ")).unwrap_or_default()}{status}</p>
                                <p class="tv-now">{c.now.clone().unwrap_or_else(|| "—".into())}</p>
                                <p class="tv-next">{if c.next.is_empty() { "No one waiting".to_owned() } else { format!("Next: {}", c.next.join(" · ")) }}</p>
                                {(c.waiting > c.next.len()).then(|| view! { <p class="tv-st">{format!("{} waiting", c.waiting)}</p> })}
                            </section>
                        }
                    }).collect_view().into_any()
                })}
            </div>
        </main>
    }
}

// ---------------------------------------------------------------- kiosk

#[derive(Clone, Debug, Deserialize)]
struct KioskInfo {
    clinic: String,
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
    Phone,
    Code,
    Pick,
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
    let fail = move |e: String| {
        if e == api::UNPAIRED {
            on_unpaired.run(());
        } else {
            err.set(Some(e));
        }
    };
    let restart = move || {
        step.set(Step::Phone);
        phone.set(String::new());
        code.set(String::new());
        test_code.set(None);
        verified.set(None);
        pick.set(String::new());
        err.set(None);
    };
    spawn_local(async move {
        match api::device_get::<KioskInfo>("/device/kiosk").await {
            Ok(i) => info.set(Some(i)),
            Err(e) => fail(e),
        }
    });
    // Back to the start 30 seconds after the last step, or after 2 idle minutes anywhere.
    Effect::new(move |_| {
        let s = step.get();
        let wait = if matches!(s, Step::Done(_)) { 30 } else { 120 };
        if s != Step::Phone {
            set_timeout(
                move || {
                    if step.get_untracked() == s {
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
                    verified.set(Some(v));
                    step.set(Step::Pick);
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
    view! {
        <main class="public kiosk">
            <header class="public-head"><Logo/><h1>{move || info.get().map(|i| format!("Welcome to {}", i.clinic)).unwrap_or_else(|| "Welcome".into())}</h1></header>
            <ErrorNote error=err/>
            {move || match step.get() {
                Step::Phone => view! {
                    <section class="panel section">
                        <h2>"Check in for today's appointment"</h2>
                        <p class="kiosk-value mono" class:empty=move || phone.get().is_empty()>{move || if phone.get().is_empty() { "Your mobile number".to_owned() } else { phone.get() }}</p>
                        <Keypad value=phone max=10/>
                        <button class="btn primary" disabled=move || busy.get() || phone.get().len() != 10 on:click=send>"Send code"</button>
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
                                            <span class="grow"><strong>{b.patient_name.clone()}</strong><div class="sub">{format!("{} · {when}", b.doctor_name)}</div></span>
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
                        <h2>"Almost done"</h2>
                        <p>"Please see the front desk to pay. Your token is given there."</p>
                        <button class="btn primary" on:click=move |_| restart()>"Done"</button>
                    </section>
                }.into_any(),
                Step::Done(Some(p)) => view! {
                    <section class="panel section">
                        <h2>"You're checked in"</h2>
                        <p class="kiosk-token mono">{p.token.clone()}</p>
                        <p>{format!("{}{}", p.doctor_name, p.room.clone().map(|r| format!(" · {r}")).unwrap_or_default())}</p>
                        <p class="muted">{match p.ahead {
                            0 => "You are next.".to_owned(),
                            1 => format!("1 ahead of you · about {} min", p.wait_minutes),
                            n => format!("{n} ahead of you · about {} min", p.wait_minutes),
                        }}</p>
                        <p>"Please take a seat. Watch the TV for your token."</p>
                        <button class="btn primary" on:click=move |_| restart()>"Done"</button>
                    </section>
                }.into_any(),
            }}
        </main>
    }
}
