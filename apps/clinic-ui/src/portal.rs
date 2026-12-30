//! Patient portal at `/p/<company>` (mock-up docs/mockups/patient-portal.html, port step 8c): sign in with a phone
//! code, then bookings, today's token, visits with medicines, given reports and bills for everyone on that number.
//! The sign-in stays on this phone (like today's portal) until Sign out.

use crate::api::{self, Data, q};
use crate::pages::bookings::{day_text, time_text};
use clinicflow_ui_kit::{Badge, CSS, Chips, Empty, ErrorNote, Logo, Tabs, rs};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize)]
struct Info {
    name: String,
    booking: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Person {
    id: String,
    name: String,
    mrn: String,
}

#[derive(Clone, Debug, Deserialize)]
struct People {
    #[serde(default)]
    token: Option<String>,
    people: Vec<Person>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Upcoming {
    id: String,
    starts_at: String,
    token: Option<String>,
    doctor_name: String,
    clinic_name: String,
    can_cancel: bool,
    #[serde(default)]
    can_check_in: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct TokenToday {
    token: String,
    doctor_name: String,
    room: Option<String>,
    called: bool,
    ahead: i64,
    wait_minutes: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Medicine {
    name: String,
    frequency: Option<String>,
    timing: Option<String>,
    days: Option<i64>,
    instructions: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Visit {
    id: String,
    #[serde(default)]
    paper: bool,
    day: String,
    doctor: Option<String>,
    clinic: Option<String>,
    medicines: Vec<Medicine>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct ReportRow {
    kind: String,
    id: String,
    day: String,
    title: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Bill {
    invoice_no: Option<String>,
    visit_date: String,
    total: i64,
    balance: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct ToRate {
    encounter_id: String,
    day: String,
    doctor: Option<String>,
}

/// A paper the clinic shared.
#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Paper {
    id: String,
    title: String,
    day: String,
    pdf: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Overview {
    rate: Option<ToRate>,
    upcoming: Vec<Upcoming>,
    tokens: Vec<TokenToday>,
    #[serde(default)]
    pay_at_desk: bool,
    #[serde(default)]
    documents: Vec<Paper>,
    visits: Vec<Visit>,
    reports: Vec<ReportRow>,
    bills: Vec<Bill>,
    due: i64,
    /// What can be paid online now; 0 when the clinic does not take online payment.
    #[serde(default)]
    payable: i64,
    #[serde(default)]
    pay_fee: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct ResultRow {
    name: String,
    value: String,
    range: String,
    flag: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(crate) struct Opened {
    title: String,
    patient: String,
    mrn: String,
    doctor: Option<String>,
    given_at: i64,
    corrected: bool,
    rows: Vec<ResultRow>,
    texts: Vec<(String, String)>,
}

pub(crate) fn slug() -> String {
    let path = web_sys::window().and_then(|w| w.location().pathname().ok()).unwrap_or_default();
    path.trim_start_matches("/p/").trim_matches('/').to_owned()
}

pub(crate) fn store() -> Option<web_sys::Storage> {
    web_sys::window().and_then(|w| w.local_storage().ok().flatten())
}

fn slot() -> String {
    format!("clinicflow.portal.{}", slug())
}

fn keep(token: Option<&str>) {
    api::set_token(token.map(String::from));
    if let Some(s) = store() {
        let _ = match token {
            Some(t) => s.set_item(&slot(), t),
            None => s.remove_item(&slot()),
        };
    }
}

pub(crate) fn path(rest: &str) -> String {
    format!("/portal/{}{rest}", q(&slug()))
}

/// "1-0-1, after food, 5 days".
fn how(m: &Medicine) -> String {
    let days = m.days.map(|d| if d == 1 { "1 day".into() } else { format!("{d} days") });
    [m.frequency.clone(), m.timing.clone(), days, m.instructions.clone()].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")
}

#[component]
pub fn Portal() -> impl IntoView {
    let info = RwSignal::new(None::<Info>);
    let error = RwSignal::new(None::<String>);
    let people = RwSignal::new(None::<Vec<Person>>);
    let ready = RwSignal::new(false);
    // Whose records to open first: someone just added.
    let start = RwSignal::new(None::<String>);
    crate::portal_push::manifest();
    spawn_local(async move {
        match api::get::<Data<Info>>(&path("")).await {
            Ok(i) => info.set(Some(i.data)),
            Err(e) => {
                error.set(Some(e));
                return;
            }
        }
        if let Some(t) = store().and_then(|s| s.get_item(&slot()).ok().flatten()) {
            api::set_token(Some(t));
            match api::get::<Data<People>>(&path("/me")).await {
                Ok(p) => {
                    people.set(Some(p.data.people));
                    crate::portal_push::renew().await;
                }
                Err(e) if e == api::SIGNED_OUT => keep(None),
                Err(e) => error.set(Some(e)),
            }
        }
        ready.set(true);
    });
    let sign_out = move |everywhere: bool| {
        spawn_local(async move {
            match api::post::<Value>(&path("/sign-out"), json!({"everywhere": everywhere})).await {
                Err(e) if e != api::SIGNED_OUT => error.set(Some(e)),
                _ => {
                    keep(None);
                    crate::portal_push::forget();
                    error.set(None);
                    people.set(None);
                }
            }
        });
    };
    view! {
        <style>{CSS}</style>
        <main class="public portal">
            <header class="public-head"><Logo/><h1>{move || info.get().map(|i| i.name).unwrap_or_else(|| "Patient portal".into())}</h1></header>
            <ErrorNote error=error/>
            {move || match (ready.get(), people.get()) {
                (false, _) => ().into_any(),
                (true, None) => view! { <SignIn on_in=Callback::new(move |p| people.set(Some(p)))/> }.into_any(),
                (true, Some(p)) if p.is_empty() => view! {
                    <section class="panel section">
                        <h2>"No records on this number"</h2>
                        <p class="muted">"Ask the clinic to check the mobile number they have for you."</p>
                        <button class="btn" on:click=move |_| sign_out(false)>"Use another number"</button>
                    </section>
                }.into_any(),
                (true, Some(p)) => view! {
                    <Records people=p start=start.get_untracked() on_family=Callback::new(move |(id, p): (String, Vec<Person>)| { start.set(Some(id)); people.set(Some(p)); }) booking=info.with_untracked(|i| i.as_ref().is_some_and(|i| i.booking)) on_signed_out=Callback::new(move |_| { keep(None); people.set(None); })/>
                    <footer class="row-end">
                        <button class="btn small" on:click=move |_| sign_out(true)>"Sign out on all phones"</button>
                        <button class="btn small" on:click=move |_| sign_out(false)>"Sign out"</button>
                    </footer>
                }.into_any(),
            }}
        </main>
    }
}

#[component]
fn SignIn(on_in: Callback<Vec<Person>>) -> impl IntoView {
    let phone = RwSignal::new(String::new());
    let code = RwSignal::new(String::new());
    let sent = RwSignal::new(false);
    let test_code = RwSignal::new(None::<String>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let send = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let r = api::post::<Data<Value>>(&path("/code"), json!({"phone": phone.get_untracked()})).await;
            busy.set(false);
            match r {
                Ok(v) => {
                    test_code.set(v.data["test_code"].as_str().map(String::from));
                    code.set(String::new());
                    sent.set(true);
                }
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let check = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let r = api::post::<Data<People>>(&path("/sign-in"), json!({"phone": phone.get_untracked(), "code": code.get_untracked()})).await;
            busy.set(false);
            match r {
                Ok(p) => {
                    keep(p.data.token.as_deref());
                    on_in.run(p.data.people);
                }
                Err(e) => error.set(Some(e)),
            }
        });
    };
    view! {
        <section class="panel section">
            <ErrorNote error=error/>
            {move || if sent.get() { view! {
                <form class="portal-form" on:submit=check>
                    <h2>"Enter the code"</h2>
                    <p class="muted">{format!("If {} is registered at the clinic, a 6-digit code is on its way to that phone.", phone.get_untracked())}</p>
                    {move || test_code.get().map(|c| view! { <p class="note warn">{format!("Demo clinic: the code is {c}")}</p> })}
                    <input class="input otp-input" inputmode="numeric" autocomplete="one-time-code" maxlength="6" aria-label="Code" prop:value=move || code.get() on:input=move |ev| code.set(event_target_value(&ev))/>
                    <div class="row-end">
                        <button type="button" class="btn" on:click=move |_| sent.set(false)>"Back"</button>
                        <button type="submit" class="btn primary" disabled=move || busy.get() || code.get().trim().len() != 6>"Sign in"</button>
                    </div>
                </form>
            }.into_any() } else { view! {
                <form class="portal-form" on:submit=send>
                    <h2>"See your records"</h2>
                    <div class="field">
                        <label for="pp-phone">"Mobile number you gave the clinic"</label>
                        <input id="pp-phone" class="input" inputmode="tel" autocomplete="tel" prop:value=move || phone.get() on:input=move |ev| phone.set(event_target_value(&ev))/>
                    </div>
                    <button type="submit" class="btn primary" disabled=move || busy.get() || phone.get().chars().filter(char::is_ascii_digit).count() < 10>"Send code"</button>
                </form>
            }.into_any() }}
        </section>
    }
}

#[derive(Clone, Deserialize)]
struct Choice {
    key: String,
    label: String,
}

#[derive(Clone, Default, Deserialize, serde::Serialize)]
struct Chosen {
    off: Vec<String>,
    quiet_from: Option<String>,
    quiet_to: Option<String>,
}

#[derive(Clone, Deserialize)]
struct Choices {
    kinds: Vec<Choice>,
    ways: Vec<Choice>,
    choices: Chosen,
}

/// Which messages this person wants, and when not to be disturbed.
#[component]
fn Choose() -> impl IntoView {
    let data = RwSignal::new(None::<Choices>);
    let open = RwSignal::new(false);
    let c = RwSignal::new(Chosen::default());
    let error = RwSignal::new(None::<String>);
    let saved = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let show = move |_| {
        error.set(None);
        saved.set(false);
        open.update(|o| *o = !*o);
        if open.get_untracked() {
            spawn_local(async move {
                match api::get::<Data<Choices>>(&path("/messages")).await {
                    Ok(d) => {
                        c.set(d.data.choices.clone());
                        data.set(Some(d.data));
                    }
                    Err(e) => error.set(Some(e)),
                }
            });
        }
    };
    let keep = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        busy.set(true);
        error.set(None);
        saved.set(false);
        spawn_local(async move {
            let r = api::post::<Value>(&path("/messages"), serde_json::to_value(c.get_untracked()).unwrap_or_default()).await;
            busy.set(false);
            match r {
                Ok(_) => saved.set(true),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let boxes = move |list: Vec<Choice>| {
        list.into_iter()
            .map(|k| {
                let (a, b) = (k.key.clone(), k.key);
                view! {
                    <label class="check">
                        <input type="checkbox" prop:checked=move || c.with(|c| !c.off.contains(&a))
                            on:change=move |e| { let on = event_target_checked(&e); let b = b.clone(); saved.set(false); c.update(|c| { c.off.retain(|o| *o != b); if !on { c.off.push(b); } }) }/>
                        {k.label}
                    </label>
                }
            })
            .collect_view()
    };
    let time = move |id: &'static str, label: &'static str, from: bool| {
        view! {
            <div class="field">
                <label for=id>{label}</label>
                <input id=id class="input" type="time" prop:value=move || c.with(|c| if from { c.quiet_from.clone() } else { c.quiet_to.clone() }).unwrap_or_default()
                    on:input=move |e| { let v = Some(event_target_value(&e)).filter(|v| !v.is_empty()); saved.set(false); c.update(|c| if from { c.quiet_from = v } else { c.quiet_to = v }) }/>
            </div>
        }
    };
    let quiet = Memo::new(move |_| c.with(|c| c.quiet_from.is_some() || c.quiet_to.is_some()));
    view! {
        <section class="panel section">
            <div class="spread">
                <div><strong>"Messages from the clinic"</strong><div class="sub">"Choose which ones you get, and when not to be disturbed."</div></div>
                <button type="button" class="btn small" aria-expanded=move || open.get().to_string() on:click=show>{move || if open.get() { "Close" } else { "Change" }}</button>
            </div>
            <ErrorNote error=error/>
            {move || (open.get()).then(|| data.get()).flatten().map(|d| view! {
                <form class="portal-form" on:submit=keep>
                    <div class="switch-list">{boxes(d.kinds)}</div>
                    <strong>"By"</strong>
                    <div class="switch-list">{boxes(d.ways)}</div>
                    <label class="check">
                        <input type="checkbox" prop:checked=move || quiet.get()
                            on:change=move |e| { let on = event_target_checked(&e); saved.set(false); c.update(|c| { c.quiet_from = on.then(|| "21:00".into()); c.quiet_to = on.then(|| "07:00".into()); }) }/>
                        "Quiet hours"
                    </label>
                    {move || quiet.get().then(|| view! {
                        <div class="quiet">{time("pp-from", "From", true)}{time("pp-to", "To", false)}</div>
                        <p class="muted small">"Messages wait until your quiet hours are over. Your token and turn still come at once."</p>
                    })}
                    <div class="row-end">
                        <Show when=move || saved.get()><span class="muted">"Saved"</span></Show>
                        <button type="submit" class="btn primary" disabled=move || busy.get()>"Save"</button>
                    </div>
                </form>
            })}
        </section>
    }
}

/// Someone else in the family, on the same number.
#[component]
fn AddPerson(done: Callback<(String, Vec<Person>)>, on_signed_out: Callback<()>) -> impl IntoView {
    let open = RwSignal::new(false);
    let (name, age, gender) = (RwSignal::new(String::new()), RwSignal::new(String::new()), RwSignal::new(String::new()));
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let add = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Ok(years) = age.get_untracked().trim().parse::<i64>() else { return error.set(Some("Write the age in whole years; 0 for a baby".into())) };
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let body = json!({"name": name.get_untracked(), "gender": gender.get_untracked(), "age": years});
            match api::post::<Data<Added>>(&path("/people"), body).await {
                Ok(a) => done.run((a.data.id, a.data.people)),
                Err(e) if e == api::SIGNED_OUT => on_signed_out.run(()),
                Err(e) => {
                    error.set(Some(e));
                    busy.set(false);
                }
            }
        });
    };
    view! {
        <Show when=move || open.get() fallback=move || view! { <div class="row-end"><button class="btn small" on:click=move |_| open.set(true)>"Add a family member"</button></div> }>
            <section class="panel section">
                <h2>"Add a family member"</h2>
                <form class="portal-form" on:submit=add>
                    <div class="field"><label for="fam-name">"Full name"</label>
                        <input id="fam-name" class="input" required maxlength="120" autocomplete="off" prop:value=move || name.get() on:input=move |e| name.set(event_target_value(&e))/></div>
                    <div class="field"><label for="fam-age">"Age in years"</label>
                        <input id="fam-age" class="input" required inputmode="numeric" autocomplete="off" prop:value=move || age.get() on:input=move |e| age.set(event_target_value(&e))/></div>
                    <div class="field"><label for="fam-gender">"Gender"</label>
                        <select id="fam-gender" class="input" required on:change=move |e| gender.set(event_target_value(&e))>
                            <option value="">"Choose"</option><option value="female">"Female"</option><option value="male">"Male"</option><option value="other">"Other"</option>
                        </select></div>
                    <ErrorNote error=error/>
                    <div class="row-end">
                        <button class="btn" type="button" on:click=move |_| { error.set(None); open.set(false) }>"Cancel"</button>
                        <button class="btn primary" disabled=move || busy.get()>"Add"</button>
                    </div>
                </form>
            </section>
        </Show>
    }
}

#[derive(Clone, Debug, Deserialize)]
struct Added {
    id: String,
    people: Vec<Person>,
}

#[component]
fn Records(
    people: Vec<Person>,
    start: Option<String>,
    on_family: Callback<(String, Vec<Person>)>,
    booking: bool,
    on_signed_out: Callback<()>,
) -> impl IntoView {
    let who = RwSignal::new(start.filter(|s| people.iter().any(|p| p.id == *s)).unwrap_or_else(|| people[0].id.clone()));
    let tab = RwSignal::new("home".to_string());
    let data = RwSignal::new(None::<Overview>);
    let opened = RwSignal::new(None::<Opened>);
    let error = RwSignal::new(None::<String>);
    let cancelling = RwSignal::new(None::<String>);
    let failed = move |e: String| if e == api::SIGNED_OUT { on_signed_out.run(()) } else { error.set(Some(e)) };
    let load = move || {
        let id = who.get_untracked();
        spawn_local(async move {
            let r = api::get::<Data<Overview>>(&path(&format!("/people/{id}"))).await;
            // Another person was picked meanwhile.
            if who.try_get_untracked().as_ref() != Some(&id) {
                return;
            }
            match r {
                Ok(d) => data.set(Some(d.data)),
                Err(e) => failed(e),
            }
        });
    };
    Effect::new(move |_| {
        who.track();
        data.set(None);
        opened.set(None);
        cancelling.set(None);
        error.set(None);
        load();
    });
    Effect::new(move |_| {
        tab.track();
        opened.set(None);
    });
    let open = move |kind: String, report: String| {
        let id = who.get_untracked();
        error.set(None);
        spawn_local(async move {
            let r = api::get::<Data<Opened>>(&path(&format!("/people/{id}/reports/{kind}/{report}"))).await;
            if who.try_get_untracked().as_ref() != Some(&id) {
                return;
            }
            match r {
                Ok(d) => opened.set(Some(d.data)),
                Err(e) => failed(e),
            }
        });
    };
    let paper = move |visit: String| {
        let id = who.get_untracked();
        error.set(None);
        spawn_local(async move {
            match api::post::<Data<Value>>(&path(&format!("/people/{id}/visits/{visit}/prescription")), json!({})).await {
                Ok(d) => api::open(d.data["url"].as_str().unwrap_or_default()),
                Err(e) => failed(e),
            }
        });
    };
    let paying = RwSignal::new(false);
    let practiced = RwSignal::new(false);
    let pay = move |_| {
        let id = who.get_untracked();
        error.set(None);
        paying.set(true);
        spawn_local(async move {
            match api::post::<Data<Value>>(&path(&format!("/people/{id}/pay")), json!({})).await {
                Ok(d) => match d.data["url"].as_str() {
                    // The same tab: phones block a new one opened after a wait. Razorpay brings the patient back here.
                    Some(url) => {
                        if let Some(w) = web_sys::window() {
                            let _ = w.location().set_href(url);
                        }
                    }
                    None => {
                        practiced.set(true);
                        load();
                    }
                },
                Err(e) => failed(e),
            }
            paying.set(false);
        });
    };
    let cancel = move |id: String| {
        spawn_local(async move {
            match api::post::<Value>(&path(&format!("/bookings/{id}/cancel")), json!({})).await {
                Ok(_) => {
                    cancelling.set(None);
                    load();
                }
                Err(e) => failed(e),
            }
        });
    };
    let arriving = RwSignal::new(false);
    let check_in = move |id: String| {
        arriving.set(true);
        error.set(None);
        spawn_local(async move {
            match api::post::<Value>(&path(&format!("/bookings/{id}/check-in")), json!({})).await {
                Ok(_) => load(),
                Err(e) => failed(e),
            }
            arriving.set(false);
        });
    };
    let document = move |doc: String| {
        let id = who.get_untracked();
        error.set(None);
        spawn_local(async move {
            match api::post::<Data<Value>>(&path(&format!("/people/{id}/documents/{doc}")), json!({})).await {
                Ok(d) => api::open(d.data["url"].as_str().unwrap_or_default()),
                Err(e) => failed(e),
            }
        });
    };
    let names: Vec<(String, String)> = people.iter().map(|p| (p.id.clone(), p.name.clone())).collect();
    let book_link = format!("/book/{}", slug());
    view! {
        {(names.len() > 1).then(|| view! { <Chips options=names.clone() selected=who label="Whose records"/> })}
        {(names.len() == 1).then(|| view! { <p class="muted">{format!("{}, {}", people[0].name, people[0].mrn)}</p> })}
        <AddPerson done=on_family on_signed_out=on_signed_out/>
        <Tabs options=vec![("home".into(), "Home".into()), ("visits".into(), "Visits".into()), ("reports".into(), "Reports".into()), ("documents".into(), "Documents".into()), ("bills".into(), "Bills".into())] selected=tab label="Show"/>
        <ErrorNote error=error/>
        {move || {
            if let Some(r) = opened.get() {
                return view! { <Report r=r back=Some(Callback::new(move |_| opened.set(None)))/> }.into_any();
            }
            let Some(d) = data.get() else { return view! { <p class="muted">"Loading…"</p> }.into_any() };
            match tab.get().as_str() {
                "visits" => if d.visits.is_empty() { view! { <Empty title="No visits yet"/> }.into_any() } else {
                    d.visits.into_iter().map(|v| view! {
                        <section class="panel section">
                            <div class="spread"><div><strong>{day_text(&v.day)}" "{v.day.get(..4).unwrap_or("").to_owned()}</strong>
                                <div class="sub">{[v.doctor, v.clinic].into_iter().flatten().collect::<Vec<_>>().join(", ")}</div></div>
                                {v.paper.then(|| { let id = v.id.clone(); view! { <button class="btn small" on:click=move |_| paper(id.clone())>"Prescription"</button> } })}</div>
                            {(!v.medicines.is_empty()).then(|| view! {
                                <ul class="portal-meds">{v.medicines.iter().map(|m| view! { <li><strong>{m.name.clone()}</strong><div class="sub">{how(m)}</div></li> }).collect_view()}</ul>
                            })}
                        </section>
                    }).collect_view().into_any()
                },
                "reports" => if d.reports.is_empty() { view! { <Empty title="No reports yet" hint="Reports show here once the clinic gives them."/> }.into_any() } else {
                    view! { <section class="panel"><div class="list">
                        {d.reports.into_iter().map(|r| {
                            let (kind, id) = (r.kind.clone(), r.id.clone());
                            view! {
                                <button class="li" on:click=move |_| open(kind.clone(), id.clone())>
                                    <span class="grow"><strong>{r.title.clone()}</strong>
                                        <div class="sub">{format!("{}, {} {}", if r.kind == "lab" { "Lab" } else { "Scan" }, day_text(&r.day), r.day.get(..4).unwrap_or(""))}</div></span>
                                    <span class="sub">"Open"</span>
                                </button>
                            }
                        }).collect_view()}
                    </div></section> }.into_any()
                },
                "documents" => if d.documents.is_empty() { view! { <Empty title="No documents yet" hint="Papers the clinic has shared with you show here."/> }.into_any() } else {
                    view! {
                        <p class="muted">"Papers the clinic has shared with you."</p>
                        <section class="panel"><div class="list">
                            {d.documents.into_iter().map(|x| view! {
                                <div class="li">
                                    <span class="grow"><strong>{x.title}</strong><div class="sub">{format!("{}, {}", if x.pdf { "PDF" } else { "Photo" }, day_text(&x.day))}</div></span>
                                    <button class="btn small" on:click=move |_| document(x.id.clone())>"Open"</button>
                                </div>
                            }).collect_view()}
                        </div></section>
                    }.into_any()
                },
                "bills" => if d.bills.is_empty() { view! { <Empty title="No bills yet"/> }.into_any() } else {
                    let (due, payable, fee) = (d.due, d.payable, d.pay_fee);
                    view! {
                        <Show when=move || practiced.get()><p class="note-ok">"Practice clinic: the bill was marked paid and no money was taken."</p></Show>
                        {(due > 0 && payable == 0).then(|| view! { <p class="note-warn">{format!("{} to pay. You can pay at the clinic.", rs(due))}</p> })}
                        {(payable > 0).then(|| view! {
                            <section class="panel section">
                                <strong>{format!("{} to pay", rs(payable))}</strong>
                                <p class="muted">"Pay by UPI, card or net banking, or at the clinic."</p>
                                <button class="btn primary" disabled=move || paying.get() on:click=pay>{format!("Pay {} online", rs(payable + fee))}</button>
                                {(fee > 0).then(|| view! { <p class="muted small">{format!("Includes {} for paying online. At the clinic there is no fee.", rs(fee))}</p> })}
                            </section>
                        })}
                        <section class="panel"><div class="list">
                            {d.bills.into_iter().map(|b| view! {
                                <div class="li">
                                    <span class="grow"><strong>{b.invoice_no.clone().unwrap_or_default()}</strong><div class="sub">{format!("{} {}", day_text(&b.visit_date), b.visit_date.get(..4).unwrap_or(""))}</div></span>
                                    <span class="right"><b>{rs(b.total)}</b>{if b.balance > 0 { view! { <Badge tone="warn">{format!("{} due", rs(b.balance))}</Badge> }.into_any() } else { view! { <Badge tone="ok">"Settled"</Badge> }.into_any() }}</span>
                                </div>
                            }).collect_view()}
                        </div></section>
                    }.into_any()
                },
                _ => {
                    let nothing = d.tokens.is_empty() && d.upcoming.is_empty() && !d.pay_at_desk;
                    let link = book_link.clone();
                    let rate = d.rate.clone();
                    view! {
                        {d.tokens.into_iter().map(|t| view! {
                            <section class="panel section">
                                <p class="muted">"You are checked in"</p>
                                <strong class="portal-token">{t.token.clone()}</strong>
                                <p>{if t.called {
                                    format!("It is your turn. Go to {}{}.", t.doctor_name, t.room.clone().map(|r| format!(", {r}")).unwrap_or_default())
                                } else if t.ahead == 0 {
                                    format!("{}. You are next.", t.doctor_name)
                                } else {
                                    format!("{}, {} ahead of you, about {} min.", t.doctor_name, t.ahead, t.wait_minutes)
                                }}</p>
                                {(!t.called).then(|| view! { <button class="btn small" on:click=move |_| load()>"Check again"</button> })}
                            </section>
                        }).collect_view()}
                        {d.pay_at_desk.then(|| view! { <section class="panel section"><strong>"Please pay at the front desk"</strong><p class="muted">"Your token is given after you pay."</p></section> })}
                        {d.upcoming.into_iter().map(|a| {
                            let arrived = a.id.clone();
                            let (id, id2, id3) = (a.id.clone(), a.id.clone(), a.id.clone());
                            let at = a.token.clone().map(|t| format!("token {t}")).unwrap_or_else(|| time_text(a.starts_at.get(11..16).unwrap_or("")));
                            view! {
                                <section class="panel section">
                                    <div><strong>{format!("{}, {at}", day_text(a.starts_at.get(..10).unwrap_or("")))}</strong><div class="sub">{format!("{}, {}", a.doctor_name, a.clinic_name)}</div></div>
                                    {a.can_check_in.then(move || view! { <button class="btn primary" disabled=move || arriving.get() on:click=move |_| check_in(arrived.clone())>"I am at the clinic: check in"</button> })}
                                    {a.can_cancel.then(move || view! {
                                        {move || if cancelling.get().as_ref() == Some(&id) {
                                            let id = id2.clone();
                                            view! { <div class="row-end">
                                                <button class="btn" on:click=move |_| cancelling.set(None)>"Keep it"</button>
                                                <button class="btn danger" on:click=move |_| cancel(id.clone())>"Yes, cancel"</button>
                                            </div> }.into_any()
                                        } else {
                                            let id = id3.clone();
                                            view! { <div class="row-end"><button class="btn small" on:click=move |_| cancelling.set(Some(id.clone()))>"Cancel booking…"</button></div> }.into_any()
                                        }}
                                    })}
                                </section>
                            }
                        }).collect_view()}
                        {nothing.then(|| view! { <Empty title="No bookings coming up"/> })}
                        {booking.then(|| view! { <a class="btn primary" href=link>"Book an appointment"</a> })}
                        {rate.map(|r| view! { <Rate r=r failed=Callback::new(failed)/> })}
                        <crate::portal_push::PushCard/>
                        <Choose/>
                    }.into_any()
                }
            }
        }}
    }
}

#[component]
pub(crate) fn Report(r: Opened, back: Option<Callback<()>>) -> impl IntoView {
    view! {
        <section class="panel section">
            <div><h2>{r.title}</h2><div class="sub">{format!("{}, {}", r.patient, r.mrn)}</div>
                {r.doctor.map(|d| view! { <div class="sub">{format!("Asked by {d}")}</div> })}
                {(r.given_at > 0).then(|| view! { <div class="sub">{format!("Given {}", crate::util::day_text(&crate::pages::bills::day_of(r.given_at)))}</div> })}</div>
            {r.corrected.then(|| view! { <p class="note-warn">"This is a corrected report."</p> })}
            {(!r.rows.is_empty()).then(|| view! {
                <div class="list">
                    {r.rows.into_iter().map(|x| view! {
                        <div class="li"><span class="grow"><strong>{x.name}</strong>{(!x.range.is_empty()).then(|| view! { <div class="sub">{format!("Normal {}", x.range)}</div> })}</span>
                            <span class="right"><b>{x.value}</b>{(!x.flag.is_empty()).then(|| view! { <Badge tone="warn">{x.flag}</Badge> })}</span></div>
                    }).collect_view()}
                </div>
            })}
            {r.texts.into_iter().map(|(label, t)| view! { <div><h3>{label}</h3><p class="portal-text">{t}</p></div> }).collect_view()}
            <p class="muted small">"Talk to your doctor about what this means for you."</p>
            <div class="row-end">
                {back.map(|b| view! { <button class="btn" on:click=move |_| b.run(())>"Back"</button> })}
                <button class="btn primary" on:click=move |_| { if let Some(w) = web_sys::window() { let _ = w.print(); } }>"Print or save"</button>
            </div>
        </section>
    }
}

const WORDS: [&str; 5] = ["Very poor", "Poor", "Okay", "Good", "Very good"];

/// The last visit in 1 to 5 stars, once (port step 9e).
#[component]
fn Rate(r: ToRate, failed: Callback<String>) -> impl IntoView {
    let stars = RwSignal::new(0_usize);
    let comment = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    // Sent; with the clinic's Google review link when it has one.
    let done = RwSignal::new(None::<Option<String>>);
    let id = r.encounter_id;
    let send = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let url = path(&format!("/visits/{id}/feedback"));
        busy.set(true);
        spawn_local(async move {
            let res = api::post::<Data<Value>>(&url, json!({"rating": stars.get_untracked(), "comment": comment.get_untracked()})).await;
            busy.set(false);
            match res {
                Ok(v) => done.set(Some(v.data["review_url"].as_str().filter(|u| u.starts_with("https://")).map(String::from))),
                Err(e) => failed.run(e),
            }
        });
    };
    let what = [r.doctor, Some(day_text(&r.day))].into_iter().flatten().collect::<Vec<_>>().join(", ");
    view! {
        <section class="panel section" aria-live="polite">
            <Show when=move || done.get().is_none() fallback=move || view! {
                <strong>"Thank you for telling us."</strong>
                {done.get().flatten().map(|u| view! {
                    <p class="muted">"You can also review us on Google."</p>
                    <a class="btn" href=u target="_blank" rel="noopener noreferrer">"Review on Google"</a>
                })}
            }>
                <form class="portal-form" on:submit=send.clone()>
                    <div><strong>"How was your visit?"</strong><div class="sub">{what.clone()}</div></div>
                    <div class="stars" role="radiogroup" aria-label="Stars">
                        {(1..=5_usize).map(|n| view! {
                            <button type="button" role="radio" class:on=move || stars.get().max(n) == stars.get() aria-checked=move || (stars.get() == n).to_string()
                                aria-label=format!("{n} of 5, {}", WORDS[n - 1]) on:click=move |_| stars.set(n)>"★"</button>
                        }).collect_view()}
                        <span class="sub">{move || stars.get().checked_sub(1).map(|i| WORDS[i])}</span>
                    </div>
                    <Show when=move || stars.get() != 0>
                        <div class="field">
                            <label for="pp-comment">"Anything to add? (optional)"</label>
                            <textarea id="pp-comment" class="input" rows="3" maxlength="1000" prop:value=move || comment.get() on:input=move |ev| comment.set(event_target_value(&ev))></textarea>
                        </div>
                        <button type="submit" class="btn primary" disabled=move || busy.get()>"Send"</button>
                    </Show>
                </form>
            </Show>
        </section>
    }
}
