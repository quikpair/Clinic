//! Online booking for patients at `/book/<company>` (mock-up docs/mockups/bookings.html, screen 5): doctor, day and
//! time, mobile number and a 6-digit code, who the appointment is for, then the confirmation (print or cancel).

use crate::api::{self, Data, q};
use crate::pages::bookings::{day_text, time_text};
use clinicflow_domain::Paise;
use clinicflow_domain::booking::{Day, add_days};
use clinicflow_domain::booking_steps::{self as rules, Block, Steps};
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
    #[serde(default)]
    pay: Option<Pay>,
}

/// What is asked with the booking.
#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Pay {
    amount: i64,
    #[serde(default)]
    fee: i64,
    required: bool,
}

#[derive(Clone, Debug, Deserialize)]
struct Clinic {
    id: String,
    steps: Steps,
}

#[derive(Clone, Debug, Deserialize)]
struct Free {
    id: String,
    title: String,
    #[serde(default)]
    description: String,
}

#[derive(Clone, Debug, Deserialize)]
struct Info {
    name: String,
    doctors: Vec<Doctor>,
    clinics: Vec<Clinic>,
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
    #[serde(default)]
    hold_expires_at: Option<i64>,
    #[serde(default)]
    paid: Option<i64>,
    #[serde(default)]
    pay: Option<Link>,
    #[serde(default)]
    after: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Link {
    amount: i64,
    #[serde(default)]
    url: Option<String>,
    practice: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Time,
    Code,
    Done,
    /// Staff give the time.
    Asked,
}

/// Morning, afternoon or evening instead of a time.
const PARTS: [(&str, &str); 4] = [("any", "Any time"), ("morning", "Morning"), ("afternoon", "Afternoon"), ("evening", "Evening")];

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
    let free = RwSignal::new(None::<Vec<Free>>);
    let period = RwSignal::new("any".to_owned());
    let answers = RwSignal::new(serde_json::Map::new());
    // One key for one try, so a second tap does not book twice.
    let key = StoredValue::new(format!("{}", js_sys::Math::random()));
    let blocks = move || {
        let clinic = doctor.get().split_once('|').map(|(_, c)| c.to_owned()).unwrap_or_default();
        info.with(|i| i.as_ref().and_then(|i| i.clinics.iter().find(|c| c.id == clinic)).map(|c| c.steps.blocks.clone())).unwrap_or_default()
    };
    let mode = Memo::new(move |_| rules::find(&blocks(), "time").map(|b| b.mode.clone()).unwrap_or_default());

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
        // With the first free times the day comes with the choice.
        let d = if mode.get() == "next_available" { date.get_untracked() } else { date.get() };
        time.set(None);
        day.set(None);
        free.set(None);
        if doc.is_empty() || d.is_empty() {
            return;
        }
        if mode.get() == "next_available" {
            spawn_local(async move {
                match api::get::<Data<Vec<Free>>>(&format!("/public/{}/earliest?doctor={}&clinic={}", q(&slug.get_value()), q(&doc), q(&clinic))).await {
                    Ok(r) => free.set(Some(r.data)),
                    Err(e) => err.set(Some(e)),
                }
            });
            return;
        }
        if mode.get() == "request" {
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
        let window = rules::find(&blocks(), "date").and_then(|b| b.days_ahead).unwrap_or(14).clamp(1, window);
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
        let ask = mode.get_untracked() == "request";
        let picked = time.get_untracked();
        if picked.is_none() && !ask {
            return;
        }
        let (doc, clinic) = doctor.get_untracked().split_once('|').map(|(a, b)| (a.to_owned(), b.to_owned())).unwrap_or_default();
        let w = who.get_untracked();
        let mut body = json!({"ticket": v.ticket, "practitioner_id": doc, "clinic_id": clinic, "date": date.get_untracked(), "idempotency_key": key.get_value(), "answers": answers.get_untracked()});
        if let Some(o) = body.as_object_mut() {
            match picked {
                Some((t, token)) => o.insert(if token { "session".into() } else { "time".into() }, t.into()),
                None => o.insert("period".into(), period.get_untracked().into()),
            };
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
            let r = api::post::<Data<Value>>(&format!("/public/{}/book", q(&slug.get_value())), body).await;
            busy.set(false);
            match r {
                Ok(b) if b.data["asked"].is_string() => step.set(Step::Asked),
                Ok(b) => {
                    booked.set(serde_json::from_value(b.data).ok());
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
    // While it waits for the money: look again every few seconds.
    let look = move |path: &'static str| {
        let (Some(v), Some(b)) = (verified.get_untracked(), booked.get_untracked()) else { return };
        spawn_local(async move {
            if let Ok(r) = api::post::<Data<Booked>>(&format!("/public/{}/{path}", q(&slug.get_value())), json!({"ticket": v.ticket, "id": b.id})).await {
                let over = b.status == "pending_payment" && r.data.status == "cancelled";
                booked.set(Some(Booked { status: if over { "over".into() } else { r.data.status.clone() }, ..r.data }));
            }
        });
    };
    if let Ok(h) = set_interval_with_handle(
        move || {
            if booked.with_untracked(|b| b.as_ref().is_some_and(|b| b.pay.is_some() && b.status != "over" && b.status != "cancelled")) {
                look("booking");
            }
        },
        std::time::Duration::from_secs(6),
    ) {
        on_cleanup(move || h.clear());
    }
    let again = move |_| {
        booked.set(None);
        time.set(None);
        key.set_value(format!("{}", js_sys::Math::random()));
        // The free times of the day may have changed.
        doctor.update(|_| {});
        step.set(Step::Time);
    };
    let to_pay = move || chosen().and_then(|d| d.pay).filter(|p| p.required).map(|p| (p.amount, p.fee));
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
                        {move || (mode.get() != "next_available").then(|| view! { <Chips options=days().into_iter().map(|d| (d.clone(), day_text(&d))).collect() selected=date label="Day"/> })}
                        {move || match day.get() {
                            _ if mode.get() == "request" => view! {
                                <Chips options=PARTS.iter().map(|p| (p.0.to_owned(), p.1.to_owned())).collect() selected=period label="Part of the day"/>
                                <p class="muted small">"Our staff will give you the exact time."</p>
                            }.into_any(),
                            _ if mode.get() == "next_available" => match free.get() {
                                None => view! { <p class="muted">"Loading…"</p> }.into_any(),
                                Some(f) if f.is_empty() => view! { <p class="muted">"No free times right now. Please call the clinic."</p> }.into_any(),
                                Some(f) => view! {
                                    <div class="slots" role="radiogroup" aria-label="First free times">
                                        {f.into_iter().filter_map(|x| {
                                            // `2026-12-25|t|10:30`
                                            let mut p = x.id.splitn(3, '|').map(str::to_owned);
                                            let (d, k, t) = (p.next()?, p.next()? == "s", p.next()?);
                                            let me = (d.clone(), t.clone(), k);
                                            let words = if x.description.is_empty() { x.title } else { format!("{}, {}", x.title, x.description) };
                                            Some(view! { <button type="button" role="radio" class="slot" class:on=move || date.get() == me.0 && time.get() == Some((me.1.clone(), me.2))
                                                on:click=move |_| { if date.get_untracked() != d { date.set(d.clone()); } time.set(Some((t.clone(), k))); }>{words}</button> })
                                        }).collect_view()}
                                    </div>
                                }.into_any(),
                            },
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
                        <button class="btn primary" disabled=move || busy.get() || (time.get().is_none() && mode.get() != "request") || phone.get().chars().filter(|c| c.is_ascii_digit()).count() < 10 on:click=send_code>"Send code"</button>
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
                                {(!v.patients.is_empty()).then(|| view! { <div class="list" role="radiogroup">
                                    {v.patients.into_iter().map(|p| {
                                        let id = p.id.clone();
                                        let id2 = p.id.clone();
                                        view! { <label class="check"><input type="radio" name="who" prop:checked=move || who.get() == id on:change=move |_| who.set(id2.clone())/>{p.name}</label> }
                                    }).collect_view()}
                                    <label class="check"><input type="radio" name="who" prop:checked=move || who.get().is_empty() on:change=move |_| who.set(String::new())/>"Someone else"</label>
                                </div> })}
                                {move || who.get().is_empty().then(|| view! {
                                    <div class="fields">
                                        <div class="field"><label for="pb-name">"Name"</label><input id="pb-name" class="input" prop:value=move || new_name.get() on:input=move |ev| new_name.set(event_target_value(&ev))/></div>
                                        <div class="field"><label for="pb-age">"Age"</label><input id="pb-age" class="input" inputmode="numeric" prop:value=move || new_age.get() on:input=move |ev| new_age.set(event_target_value(&ev))/></div>
                                    </div>
                                    <Chips options=vec![("female".into(), "Female".into()), ("male".into(), "Male".into()), ("other".into(), "Other".into())] selected=new_gender label="Gender"/>
                                })}
                                {move || blocks().into_iter().filter(|b| matches!(b.kind.as_str(), "question" | "consent")).map(|b| ask(b, answers)).collect_view()}
                                {move || to_pay().map(|(p, fee)| view! { <p class="muted small">{format!("You pay {} on the next page to confirm the booking{}.", Paise(p + fee), if fee > 0 { format!(" ({} of it for paying online)", Paise(fee)) } else { String::new() })}</p> })}
                                <button class="btn primary" disabled=move || busy.get() || (who.get().is_empty() && new_name.get().trim().is_empty()) on:click=book>
                                    {move || match time.get() { _ if to_pay().is_some() => "Go to payment".into(), None => "Send request".into(), Some((t, false)) => format!("Book {}", time_text(&t)), _ => "Book a token".into() }}
                                </button>
                            }.into_any(),
                        }}
                    </section>
                }.into_any(),
                Step::Done => view! {
                    <section class="panel section">
                        {move || booked.get().map(|b| {
                            if b.status == "over" {
                                return view! {
                                    <h2>"Booking not confirmed"</h2>
                                    <p>"The payment did not reach us in time, so the time was given back. If you did pay, the clinic will give the money back or offer another time."</p>
                                    <button class="btn primary" on:click=again>"Book again"</button>
                                }.into_any();
                            }
                            let cancelled = b.status == "cancelled";
                            let waiting = b.status == "pending_payment";
                            let pay = b.pay.clone().filter(|_| !cancelled);
                            let until = b.hold_expires_at.filter(|_| waiting).map(crate::util::clock);
                            view! {
                                <h2>{if cancelled { "Booking cancelled" } else if waiting { "Pay to confirm" } else { "Booked" }}</h2>
                                <p><strong>{when(&b)}</strong><br/>{format!("{} · {}", b.doctor_name, b.clinic_name)}<br/>{format!("For {}", b.patient_name)}</p>
                                <p class="muted small">{format!("Booking no. {}. Please come 10 minutes early.", b.appointment_no)}</p>
                                {b.paid.map(|p| view! { <p class="note ok">{format!("Paid {}", Paise(p))}</p> })}
                                {(!waiting && !cancelled).then(|| b.after.iter().map(|l| view! { <p class="small">{l.clone()}</p> }).collect_view())}
                                {pay.map(|p| {
                                    let amount = Paise(p.amount);
                                    let label = format!("Pay {amount}");
                                    view! {
                                        <p class=if waiting { "note warn" } else { "muted small" }>{match until {
                                            Some(t) => format!("Pay {amount} to confirm. We keep this time for you until {t}."),
                                            None => "If you like, pay now and skip the queue at the counter.".to_owned(),
                                        }}</p>
                                        {if p.practice {
                                            view! { <button class="btn primary" on:click=move |_| look("practice-pay")>{format!("{label} (practice)")}</button> }.into_any()
                                        } else {
                                            view! { <a class="btn primary" target="_blank" rel="noopener" href=p.url.unwrap_or_default()>{label}</a> }.into_any()
                                        }}
                                        {waiting.then(|| view! { <p class="muted small">"After paying, come back to this page."</p> })}
                                    }
                                })}
                                {(!cancelled).then(|| view! {
                                    <div class="row-end">
                                        <button class="btn" class:hidden=waiting on:click=move |_| { if let Some(w) = web_sys::window() { let _ = w.print(); } }>"Print or save"</button>
                                        <button class="btn danger" on:click=cancel>"Cancel this booking"</button>
                                    </div>
                                })}
                            }.into_any()
                        })}
                    </section>
                }.into_any(),
                Step::Asked => view! {
                    <section class="panel section">
                        <h2>"Request sent"</h2>
                        <p>{format!("We have your request for {}. Our staff will send you the exact time on WhatsApp or call you.", day_text(&date.get_untracked()))}</p>
                    </section>
                }.into_any(),
            }}
        </main>
    }
}

/// A question of the clinic, or its consent.
fn ask(b: Block, answers: RwSignal<serde_json::Map<String, Value>>) -> AnyView {
    let id = StoredValue::new(b.id.clone());
    let set = move |v: Value| {
        answers.update(|a| {
            a.insert(id.get_value(), v);
        })
    };
    let now = move || answers.with(|a| a.get(&id.get_value()).cloned()).unwrap_or(Value::Null);
    let label = if b.required || b.kind == "consent" { b.text.clone() } else { format!("{} (if you like)", b.text) };
    let help = (!b.help.is_empty()).then(|| view! { <span class="muted small">{b.help.clone()}</span> });
    if b.kind == "consent" {
        let link = (!b.link.is_empty()).then(|| view! { <a href=b.link.clone() target="_blank" rel="noopener">"Read more"</a> });
        return view! { <label class="check"><input type="checkbox" prop:checked=move || now() == true on:change=move |ev| set(event_target_checked(&ev).into())/><span>{label}" "{link}</span></label> }.into_any();
    }
    let choices = if b.answer == "yes_no" { vec!["Yes".to_owned(), "No".into()] } else { b.options.clone() };
    let many = b.answer == "multi_choice";
    if many || matches!(b.answer.as_str(), "yes_no" | "single_choice") {
        return view! {
            <fieldset class="field"><legend>{label}</legend>{help}
                <div class="slots">
                    {choices.into_iter().map(|c| {
                        let c = StoredValue::new(c);
                        let on = move || match now() { Value::Array(a) => a.iter().any(|x| *x == c.get_value()), v => v == c.get_value() };
                        let tap = move |_| {
                            if !many {
                                return set(c.get_value().into());
                            }
                            let mut a = answers.with_untracked(|a| a.get(&id.get_value()).and_then(|v| v.as_array().cloned())).unwrap_or_default();
                            match a.iter().position(|x| *x == c.get_value()) {
                                Some(i) => drop(a.remove(i)),
                                None => a.push(c.get_value().into()),
                            }
                            set(a.into());
                        };
                        view! { <button type="button" class="slot" class:on=on aria-pressed=move || on().to_string() on:click=tap>{c.get_value()}</button> }
                    }).collect_view()}
                </div>
            </fieldset>
        }
        .into_any();
    }
    let kind = match b.answer.as_str() {
        "number" => "number",
        "date" => "date",
        _ => "text",
    };
    view! { <label class="field"><span>{label}</span>{help}<input class="input" type=kind step="any" on:input=move |ev| set(event_target_value(&ev).into())/></label> }.into_any()
}
