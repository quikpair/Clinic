//! Online booking for patients at `/book/<company>` (mock-up docs/mockups/bookings.html, screen 5): doctor, day and
//! time, mobile number and a 6-digit code, who the appointment is for, then the confirmation (print or cancel).

use crate::api::{self, Data, q};
use crate::pages::bookings::{day_text, time_text};
use clinicflow_domain::booking::{Day, add_days};
use clinicflow_ui_kit::{CSS, Chips, ErrorNote, Logo};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Doctor {
    id: String,
    name: String,
    speciality: Option<String>,
    clinic_id: String,
    clinic_name: String,
    booking_window_days: i64,
}

#[derive(Clone, Debug, Deserialize)]
struct Info {
    name: String,
    doctors: Vec<Doctor>,
    today: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Person {
    id: String,
    name: String,
}

#[derive(Clone, Debug, Deserialize)]
struct Verified {
    ticket: String,
    patients: Vec<Person>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Booked {
    id: String,
    appointment_no: String,
    starts_at: String,
    token: Option<String>,
    doctor_name: String,
    clinic_name: String,
    patient_name: String,
    status: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Time,
    Code,
    Done,
}

fn slug() -> String {
    let path = web_sys::window().and_then(|w| w.location().pathname().ok()).unwrap_or_default();
    path.trim_start_matches("/book/").trim_end_matches('/').to_owned()
}

#[component]
pub fn PublicBooking() -> impl IntoView {
    let slug = StoredValue::new(slug());
    let info = RwSignal::new(None::<Info>);
    let err = RwSignal::new(None::<String>);
    let doctor = RwSignal::new(String::new());
    let date = RwSignal::new(String::new());
    let day = RwSignal::new(None::<Day>);
    let time = RwSignal::new(None::<(String, bool)>);
    let phone = RwSignal::new(String::new());
    let code = RwSignal::new(String::new());
    let test_code = RwSignal::new(None::<String>);
    let verified = RwSignal::new(None::<Verified>);
    let who = RwSignal::new(String::new());
    let new_name = RwSignal::new(String::new());
    let new_age = RwSignal::new(String::new());
    let new_gender = RwSignal::new("female".to_owned());
    let step = RwSignal::new(Step::Time);
    let booked = RwSignal::new(None::<Booked>);
    let busy = RwSignal::new(false);

    spawn_local(async move {
        match api::get::<Info>(&format!("/public/{}", q(&slug.get_value()))).await {
            Ok(i) => {
                if let Some(d) = i.doctors.first() {
                    doctor.set(format!("{}|{}", d.id, d.clinic_id));
                }
                date.set(i.today.clone());
                info.set(Some(i));
            }
            Err(e) => err.set(Some(e)),
        }
    });
    Effect::new(move |_| {
        let (doc, clinic) = doctor.get().split_once('|').map(|(a, b)| (a.to_owned(), b.to_owned())).unwrap_or_default();
        let d = date.get();
        time.set(None);
        day.set(None);
        if doc.is_empty() || d.is_empty() {
            return;
        }
        spawn_local(async move {
            match api::get::<Data<Day>>(&format!("/public/{}/availability?doctor={}&clinic={}&date={}", q(&slug.get_value()), q(&doc), q(&clinic), q(&d))).await
            {
                Ok(r) => day.set(Some(r.data)),
                Err(e) => err.set(Some(e)),
            }
        });
    });
    let chosen = move || info.get().and_then(|i| i.doctors.into_iter().find(|d| format!("{}|{}", d.id, d.clinic_id) == doctor.get()));
    let days = move || {
        let i = info.get();
        let (today, window) = (i.as_ref().map(|i| i.today.clone()).unwrap_or_default(), chosen().map(|d| d.booking_window_days).unwrap_or(7).clamp(1, 14));
        (0..window).filter_map(|n| add_days(&today, n)).collect::<Vec<_>>()
    };

    let send_code = move |_| {
        busy.set(true);
        err.set(None);
        spawn_local(async move {
            let r = api::post::<Value>(&format!("/public/{}/otp", q(&slug.get_value())), json!({"phone": phone.get_untracked()})).await;
            busy.set(false);
            match r {
                Ok(v) => {
                    test_code.set(v["test_code"].as_str().map(String::from));
                    step.set(Step::Code);
                }
                Err(e) => err.set(Some(e)),
            }
        });
    };
    let check_code = move |_| {
        busy.set(true);
        err.set(None);
        spawn_local(async move {
            let r = api::post::<Verified>(
                &format!("/public/{}/verify", q(&slug.get_value())),
                json!({"phone": phone.get_untracked(), "code": code.get_untracked()}),
            )
            .await;
            busy.set(false);
            match r {
                Ok(v) => {
                    who.set(v.patients.first().map(|p| p.id.clone()).unwrap_or_default());
                    verified.set(Some(v));
                }
                Err(e) => err.set(Some(e)),
            }
        });
    };
    let book = move |_| {
        let Some(v) = verified.get_untracked() else { return };
        let Some((t, token)) = time.get_untracked() else { return };
        let (doc, clinic) = doctor.get_untracked().split_once('|').map(|(a, b)| (a.to_owned(), b.to_owned())).unwrap_or_default();
        let w = who.get_untracked();
        let mut body = json!({"ticket": v.ticket, "practitioner_id": doc, "clinic_id": clinic, "date": date.get_untracked(), "idempotency_key": format!("{}", js_sys::Math::random())});
        if let Some(o) = body.as_object_mut() {
            o.insert(if token { "session".into() } else { "time".into() }, t.into());
            if w.is_empty() {
                o.insert("name".into(), new_name.get_untracked().into());
                o.insert("age".into(), new_age.get_untracked().trim().parse::<i64>().ok().into());
                o.insert("gender".into(), new_gender.get_untracked().into());
            } else {
                o.insert("patient_id".into(), w.into());
            }
        }
        busy.set(true);
        err.set(None);
        spawn_local(async move {
            let r = api::post::<Data<Booked>>(&format!("/public/{}/book", q(&slug.get_value())), body).await;
            busy.set(false);
            match r {
                Ok(b) => {
                    booked.set(Some(b.data));
                    step.set(Step::Done);
                }
                Err(e) if e == api::CODE_EXPIRED => {
                    verified.set(None);
                    step.set(Step::Code);
                    err.set(Some("Please enter your mobile number again".into()));
                }
                Err(e) => err.set(Some(e)),
            }
        });
    };
    let cancel = move |_| {
        let (Some(v), Some(b)) = (verified.get_untracked(), booked.get_untracked()) else { return };
        spawn_local(async move {
            match api::post::<Data<Value>>(&format!("/public/{}/cancel", q(&slug.get_value())), json!({"ticket": v.ticket, "id": b.id})).await {
                Ok(_) => booked.update(|x| {
                    if let Some(x) = x {
                        x.status = "cancelled".into()
                    }
                }),
                Err(e) => err.set(Some(e)),
            }
        });
    };
    let when = move |b: &Booked| {
        format!(
            "{}, {}",
            day_text(&b.starts_at[..10]),
            b.token.clone().map(|t| format!("token {t}")).unwrap_or_else(|| time_text(b.starts_at.get(11..16).unwrap_or("")))
        )
    };

    view! {
        <style>{CSS}</style>
        <main class="public">
            <header class="public-head"><Logo/><h1>{move || info.get().map(|i| i.name).unwrap_or_else(|| "Book an appointment".into())}</h1></header>
            <ErrorNote error=err/>
            {move || match step.get() {
                Step::Time => view! {
                    <section class="panel section">
                        <h2>"Book an appointment"</h2>
                        {move || info.get().map(|i| if i.doctors.is_empty() {
                            view! { <p class="muted">"Online booking is not open yet. Please call the clinic."</p> }.into_any()
                        } else {
                            view! {
                                <div class="field">
                                    <label for="pb-doc">"Doctor"</label>
                                    <select id="pb-doc" class="input" on:change=move |ev| doctor.set(event_target_value(&ev))>
                                        {i.doctors.into_iter().map(|d| {
                                            let k = format!("{}|{}", d.id, d.clinic_id);
                                            let sel = k == doctor.get_untracked();
                                            view! { <option value=k selected=sel>{format!("{}{} · {}", d.name, d.speciality.map(|s| format!(", {s}")).unwrap_or_default(), d.clinic_name)}</option> }
                                        }).collect_view()}
                                    </select>
                                </div>
                            }.into_any()
                        })}
                        {move || view! { <Chips options=days().into_iter().map(|d| (d.clone(), day_text(&d))).collect() selected=date label="Day"/> }}
                        {move || match day.get() {
                            None => view! { <p class="muted">"Loading…"</p> }.into_any(),
                            Some(d) if d.free == 0 => view! { <p class="muted">{d.closed.map(|c| format!("The clinic is closed: {c}. ")).unwrap_or_default()}"No free times on this day. Please try another day."</p> }.into_any(),
                            Some(d) => view! {
                                <div class="slots" role="radiogroup" aria-label="Time">
                                    {d.slots.into_iter().filter(|s| s.free).map(|s| {
                                        let t = s.time.clone();
                                        view! { <button type="button" role="radio" class="slot" class:on=move || time.get().is_some_and(|(x, k)| !k && x == t) on:click=move |_| time.set(Some((s.time.clone(), false)))>{time_text(&s.time)}</button> }
                                    }).collect_view()}
                                    {d.tokens.into_iter().filter(|t| t.open).map(|t| {
                                        let st = t.start.clone();
                                        view! { <button type="button" role="radio" class="slot" class:on=move || time.get().is_some_and(|(x, k)| k && x == st) on:click=move |_| time.set(Some((t.start.clone(), true)))>
                                            {format!("Token {}–{}", time_text(&t.start), time_text(&t.end))}</button> }
                                    }).collect_view()}
                                </div>
                            }.into_any(),
                        }}
                        <div class="field">
                            <label for="pb-phone">"Your mobile number"</label>
                            <input id="pb-phone" class="input" inputmode="tel" autocomplete="tel" prop:value=move || phone.get() on:input=move |ev| phone.set(event_target_value(&ev))/>
                        </div>
                        <button class="btn primary" disabled=move || busy.get() || time.get().is_none() || phone.get().chars().filter(|c| c.is_ascii_digit()).count() < 10 on:click=send_code>"Send code"</button>
                    </section>
                }.into_any(),
                Step::Code => view! {
                    <section class="panel section">
                        {move || match verified.get() {
                            None => view! {
                                <h2>"Enter the code"</h2>
                                <p class="muted">{format!("We sent a 6-digit code to {}.", phone.get_untracked())}</p>
                                {move || test_code.get().map(|c| view! { <p class="note warn">{format!("Test setup: the code is {c}")}</p> })}
                                <input class="input otp-input" inputmode="numeric" autocomplete="one-time-code" maxlength="6" aria-label="Code" prop:value=move || code.get() on:input=move |ev| code.set(event_target_value(&ev))/>
                                <div class="row-end">
                                    <button class="btn" on:click=move |_| step.set(Step::Time)>"Back"</button>
                                    <button class="btn primary" disabled=move || busy.get() || code.get().trim().len() != 6 on:click=check_code>"Continue"</button>
                                </div>
                            }.into_any(),
                            Some(v) => view! {
                                <h2>"Who is the appointment for?"</h2>
                                <div class="list" role="radiogroup">
                                    {v.patients.into_iter().map(|p| {
                                        let id = p.id.clone();
                                        let id2 = p.id.clone();
                                        view! { <label class="check"><input type="radio" name="who" prop:checked=move || who.get() == id on:change=move |_| who.set(id2.clone())/>{p.name}</label> }
                                    }).collect_view()}
                                    <label class="check"><input type="radio" name="who" prop:checked=move || who.get().is_empty() on:change=move |_| who.set(String::new())/>"Someone else"</label>
                                </div>
                                {move || who.get().is_empty().then(|| view! {
                                    <div class="fields">
                                        <div class="field"><label for="pb-name">"Name"</label><input id="pb-name" class="input" prop:value=move || new_name.get() on:input=move |ev| new_name.set(event_target_value(&ev))/></div>
                                        <div class="field"><label for="pb-age">"Age"</label><input id="pb-age" class="input" inputmode="numeric" prop:value=move || new_age.get() on:input=move |ev| new_age.set(event_target_value(&ev))/></div>
                                    </div>
                                    <Chips options=vec![("female".into(), "Female".into()), ("male".into(), "Male".into()), ("other".into(), "Other".into())] selected=new_gender label="Gender"/>
                                })}
                                <button class="btn primary" disabled=move || busy.get() || (who.get().is_empty() && new_name.get().trim().is_empty()) on:click=book>
                                    {move || match time.get() { Some((t, false)) => format!("Book {}", time_text(&t)), _ => "Book a token".into() }}
                                </button>
                            }.into_any(),
                        }}
                    </section>
                }.into_any(),
                Step::Done => view! {
                    <section class="panel section">
                        {move || booked.get().map(|b| {
                            let cancelled = b.status == "cancelled";
                            view! {
                                <h2>{if cancelled { "Booking cancelled" } else { "Booked" }}</h2>
                                <p><strong>{when(&b)}</strong><br/>{format!("{} · {}", b.doctor_name, b.clinic_name)}<br/>{format!("For {}", b.patient_name)}</p>
                                <p class="muted small">{format!("Booking no. {}. Please come 10 minutes early.", b.appointment_no)}</p>
                                {(!cancelled).then(|| view! {
                                    <div class="row-end">
                                        <button class="btn" on:click=move |_| { if let Some(w) = web_sys::window() { let _ = w.print(); } }>"Print or save"</button>
                                        <button class="btn danger" on:click=cancel>"Cancel this booking"</button>
                                    </div>
                                })}
                            }
                        })}
                    </section>
                }.into_any(),
            }}
        </main>
    }
}
