//! Medical certificates and referral letters (mock-up docs/mockups/certificates-referrals.html): the two sheets opened
//! beside the patient's name, the list in the patient summary, and the printed letter.

use super::bookings::day_text;
use super::consult::{Letterhead, print_head};
use super::settings::{Sheet, load, next_id, save};
use clinicflow_ui_kit::ErrorNote;
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(super) struct Certificate {
    id: String,
    certificate_no: String,
    #[serde(rename = "type")]
    kind: String,
    visit_date: String,
    from_date: Option<String>,
    to_date: Option<String>,
    diagnosis: Option<String>,
    remarks: Option<String>,
    issued_day: String,
    cancel_reason: Option<String>,
    head: Letterhead,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(super) struct Referral {
    id: String,
    to_name: String,
    specialty: Option<String>,
    reason: String,
    diagnosis: Option<String>,
    urgency: String,
    status: String,
    issued_day: String,
    cancel_reason: Option<String>,
    head: Letterhead,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub(super) struct Letters {
    certificates: Vec<Certificate>,
    referrals: Vec<Referral>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Letter {
    Certificate(Certificate),
    Referral(Referral),
}

/// Whose letter it is.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Patient {
    pub visit: String,
    pub visit_date: String,
    pub name: String,
    /// "36 years, female"
    pub about: String,
    pub mrn: String,
    pub allergies: String,
    pub diagnosis: String,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Writing {
    Certificate,
    Referral,
}

/// "24 Dec"
fn short(d: &str) -> String {
    let t = day_text(d);
    t.split_once(' ').map(|(_, d)| d.to_owned()).unwrap_or(t)
}

/// "24 Dec 2026"
fn date(d: &str) -> String {
    format!("{} {}", short(d), d.get(..4).unwrap_or_default())
}

/// Show the letter in the page, then print it.
pub(super) fn print(l: Letter, printing: RwSignal<Option<Letter>>) {
    printing.set(Some(l));
    set_timeout(
        || {
            let _ = window().print();
        },
        std::time::Duration::from_millis(300),
    );
}

/// The letter just saved, out of the answer.
fn saved(v: &Value) -> Option<Letter> {
    let l: Letters = serde_json::from_value(v["letters"].clone()).ok()?;
    let id = v["id"].as_str()?;
    let c = l.certificates.into_iter().find(|c| c.id == id).map(Letter::Certificate);
    c.or_else(|| l.referrals.into_iter().find(|r| r.id == id).map(Letter::Referral))
}

fn many(label: &'static str, hint: Option<&'static str>, value: RwSignal<String>, rows: u32) -> impl IntoView {
    let id = next_id();
    view! {
        <div class="field">
            <label for=id.clone()>{label}</label>
            <textarea id=id class="input" rows=rows prop:value=move || value.get() on:input=move |ev| value.set(event_target_value(&ev))></textarea>
            {hint.map(|h| view! { <span class="muted small">{h}</span> })}
        </div>
    }
}

fn one(label: &'static str, kind: &'static str, value: RwSignal<String>) -> impl IntoView {
    let id = next_id();
    view! {
        <div class="field">
            <label for=id.clone()>{label}</label>
            <input id=id class="input" type=kind prop:value=move || value.get() on:input=move |ev| value.set(event_target_value(&ev))/>
        </div>
    }
}

/// `done` closes the sheet and reloads; "Save & print" also prints.
fn send(
    path: String,
    body: Value,
    and_print: bool,
    busy: RwSignal<bool>,
    error: RwSignal<Option<String>>,
    printing: RwSignal<Option<Letter>>,
    done: Callback<()>,
) {
    save(path, body, busy, error, move |v| {
        done.run(());
        if let Some(l) = saved(&v).filter(|_| and_print) {
            print(l, printing);
        }
    });
}

#[component]
pub(super) fn WriteCertificate(p: Patient, printing: RwSignal<Option<Letter>>, on_close: Callback<()>, on_saved: Callback<()>) -> impl IntoView {
    let kind = RwSignal::new("sick_leave");
    let from = RwSignal::new(p.visit_date.clone());
    let to = RwSignal::new(String::new());
    let illness = RwSignal::new(p.diagnosis.clone());
    let remarks = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let visit = StoredValue::new(p.visit);
    let go = move |and_print: bool| {
        let body = json!({"type": kind.get_untracked(), "from_date": from.get_untracked(), "to_date": to.get_untracked(),
                          "diagnosis": illness.get_untracked(), "remarks": remarks.get_untracked()});
        send(format!("/consultations/{}/certificates", visit.get_value()), body, and_print, busy, error, printing, on_saved);
    };
    view! {
        <Sheet title=format!("Certificate for {}", p.name) on_close=on_close>
            <div class="sheet-body">
                <ErrorNote error=error/>
                <div class="seg" role="group" aria-label="Kind of certificate">
                    {[("sick_leave", "Sick leave"), ("fitness", "Fitness"), ("general", "Other")].map(|(k, l)| view! {
                        <button class="chip" class:on=move || kind.get() == k aria-pressed=move || (kind.get() == k).to_string() on:click=move |_| kind.set(k)>{l}</button>
                    }).collect_view()}
                </div>
                {move || match kind.get() {
                    "sick_leave" => view! {
                        <div>
                            <div class="form2">{one("Rest from", "date", from)}{one("Until", "date", to)}</div>
                            {many("Illness", Some("Leave empty if the patient does not want it shown."), illness, 2)}
                            {many("Remarks", None, remarks, 2)}
                        </div>
                    }.into_any(),
                    "fitness" => view! {
                        <div>{one("Fit for normal duties from", "date", from)}{many("Remarks", None, remarks, 2)}</div>
                    }.into_any(),
                    _ => view! { <div>{many("What should it say?", Some("It starts with who the patient is and that you examined them."), remarks, 5)}</div> }.into_any(),
                }}
            </div>
            <div class="sheet-foot">
                <button class="btn" disabled=move || busy.get() on:click=move |_| go(false)>"Save"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=move |_| go(true)>"Save & print"</button>
            </div>
        </Sheet>
    }
}

#[derive(Clone, Debug, Deserialize)]
struct Colleague {
    id: String,
    name: String,
    speciality: Option<String>,
    has_login: i64,
}

#[component]
pub(super) fn WriteReferral(p: Patient, printing: RwSignal<Option<Letter>>, on_close: Callback<()>, on_saved: Callback<()>) -> impl IntoView {
    let doctors = RwSignal::new(None::<Vec<Colleague>>);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    load("/consultations/colleagues", doctors, error);
    let outside = RwSignal::new(false);
    let to = RwSignal::new(String::new());
    let name = RwSignal::new(String::new());
    let speciality = RwSignal::new(String::new());
    let reason = RwSignal::new(String::new());
    let urgent = RwSignal::new(false);
    let visit = StoredValue::new(p.visit);
    // A clinic with one doctor can only refer outside.
    Effect::new(move |_| {
        if doctors.with(|d| d.as_ref().is_some_and(|d| d.is_empty())) {
            outside.set(true);
        }
    });
    let go = move |and_print: bool| {
        let body = if outside.get_untracked() {
            json!({"to_external": name.get_untracked(), "specialty": speciality.get_untracked(), "reason": reason.get_untracked(), "urgent": urgent.get_untracked()})
        } else {
            json!({"to_practitioner_id": to.get_untracked(), "reason": reason.get_untracked(), "urgent": urgent.get_untracked()})
        };
        send(format!("/consultations/{}/referrals", visit.get_value()), body, and_print, busy, error, printing, on_saved);
    };
    let doctor_id = StoredValue::new(next_id());
    view! {
        <Sheet title=format!("Refer {}", p.name) on_close=on_close>
            <div class="sheet-body">
                <ErrorNote error=error/>
                <Show when=move || doctors.with(|d| d.as_ref().is_some_and(|d| !d.is_empty()))>
                    <div class="seg" role="group" aria-label="Refer to">
                        {[(false, "Doctor here"), (true, "Outside")].map(|(o, l)| view! {
                            <button class="chip" class:on=move || outside.get() == o aria-pressed=move || (outside.get() == o).to_string() on:click=move |_| outside.set(o)>{l}</button>
                        }).collect_view()}
                    </div>
                </Show>
                <div>
                    {move || if outside.get() {
                        view! { {one("Doctor or hospital", "text", name)}{one("Speciality", "text", speciality)} }.into_any()
                    } else {
                        view! {
                            <div class="field">
                                <label for=doctor_id.get_value()>"Doctor"</label>
                                <select id=doctor_id.get_value() class="input" prop:value=move || to.get() on:change=move |ev| to.set(event_target_value(&ev))>
                                    <option value="">"Pick a doctor"</option>
                                    {move || doctors.get().unwrap_or_default().into_iter().map(|d| {
                                        let on = to.get_untracked() == d.id;
                                        view! { <option value=d.id selected=on>{format!("{}{}", d.name, d.speciality.map(|s| format!(" · {s}")).unwrap_or_default())}</option> }
                                    }).collect_view()}
                                </select>
                                <span class="muted small">{move || {
                                    let picked = doctors.with(|d| d.iter().flatten().find(|d| d.id == to.get()).map(|d| d.has_login == 1));
                                    match picked {
                                        Some(true) => "They get a notification, and see your reason when they open the patient.",
                                        Some(false) => "This doctor does not sign in to ClinicFlow, so print the letter for the patient.",
                                        None => "",
                                    }
                                }}</span>
                            </div>
                        }.into_any()
                    }}
                    {many("Why", None, reason, 3)}
                    <label class="check"><input type="checkbox" prop:checked=move || urgent.get() on:change=move |ev| urgent.set(event_target_checked(&ev))/>"Urgent"</label>
                </div>
            </div>
            <div class="sheet-foot">
                <button class="btn" disabled=move || busy.get() on:click=move |_| go(false)>"Save"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=move |_| go(true)>"Save & print"</button>
            </div>
        </Sheet>
    }
}

fn certificate_line(c: &Certificate) -> String {
    match (c.kind.as_str(), &c.from_date, &c.to_date) {
        ("sick_leave", Some(f), Some(t)) => format!("Sick leave, {} to {}", short(f), short(t)),
        ("fitness", ..) => "Fitness".into(),
        _ => "Certificate".into(),
    }
}

/// The part of the patient summary that lists them. Nothing is shown when there are none.
#[component]
pub(super) fn LetterList(l: Letters, printing: RwSignal<Option<Letter>>, reload: Callback<()>) -> impl IntoView {
    if l.certificates.is_empty() && l.referrals.is_empty() {
        return ().into_any();
    }
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let cancelling = RwSignal::new(None::<String>);
    let reason = RwSignal::new(String::new());
    // One row: what it is, a line under it, whether it can still be printed or cancelled.
    let row = move |day: String, title: String, under: String, cancelled: Option<String>, letter: Letter, open: bool| {
        let path = StoredValue::new(match &letter {
            Letter::Certificate(c) => format!("/certificates/{}/cancel", c.id),
            Letter::Referral(r) => format!("/referrals/{}/cancel", r.id),
        });
        let letter = StoredValue::new(letter);
        let live = cancelled.is_none();
        view! {
            <li>
                <strong>{day_text(&day)}</strong>{format!(" · {title}")}
                <div class="muted">{under}</div>
                {cancelled.map(|c| view! { <div class="hi">{format!("Cancelled: {c}")}</div> })}
                {live.then(|| view! {
                    <span class="row">
                        <button class="btn small ghost" on:click=move |_| print(letter.get_value(), printing)>"Print"</button>
                        {open.then(|| view! { <button class="btn small ghost" on:click=move |_| { reason.set(String::new()); cancelling.set(Some(path.get_value())) }>"Cancel"</button> })}
                    </span>
                })}
                <Show when=move || cancelling.get() == Some(path.get_value())>
                    <div class="inline-form">
                        <input class="input" aria-label="Why is it cancelled?" placeholder="Why, e.g. Wrong dates" prop:value=move || reason.get() on:input=move |ev| reason.set(event_target_value(&ev))/>
                        <button class="btn small danger" disabled=move || busy.get() || reason.get().trim().is_empty()
                            on:click=move |_| save(path.get_value(), json!({"reason": reason.get_untracked()}), busy, error, move |_| reload.run(()))>"Cancel it"</button>
                    </div>
                </Show>
            </li>
        }
    };
    view! {
        <section>
            <h3>"Certificates and referrals"</h3>
            <ErrorNote error=error/>
            <ul class="plain small">
                {l.referrals.into_iter().map(|r| {
                    let state = match r.status.as_str() { "seen" => " · Seen", _ if r.urgency == "urgent" => " · Urgent", _ => "" };
                    let from = r.head.doctor.clone().map(|d| format!("{d}: ")).unwrap_or_default();
                    row(r.issued_day.clone(), format!("To {}{state}", r.to_name), format!("{from}{}", r.reason), r.cancel_reason.clone(), Letter::Referral(r.clone()), r.status == "sent")
                }).collect_view()}
                {l.certificates.into_iter().map(|c| {
                    row(c.issued_day.clone(), certificate_line(&c), c.certificate_no.clone(), c.cancel_reason.clone(), Letter::Certificate(c.clone()), true)
                }).collect_view()}
            </ul>
        </section>
    }
    .into_any()
}

/// On paper only.
#[component]
pub(super) fn PrintedLetter(l: Letter, p: Patient) -> impl IntoView {
    let who = if p.about.is_empty() { String::new() } else { format!(", {}", p.about) };
    let (head, day, body) = match l {
        Letter::Certificate(c) => {
            let says = match (c.kind.as_str(), &c.from_date, &c.to_date) {
                ("sick_leave", Some(f), Some(t)) => format!(
                    "{} advised rest from {} to {}.",
                    c.diagnosis.as_ref().map(|d| format!("The patient is suffering from {d} and is")).unwrap_or_else(|| "The patient is".into()),
                    date(f),
                    date(t)
                ),
                ("fitness", from, _) => {
                    format!("The patient is medically fit to resume normal duties{}.", from.as_ref().map(|f| format!(" from {}", date(f))).unwrap_or_default())
                }
                _ => String::new(),
            };
            let title = if c.kind == "fitness" { "Fitness certificate" } else { "Medical certificate" };
            let body = view! {
                <h2>{title}</h2><p class="rx-no">{c.certificate_no}</p>
                <p>"This is to certify that "<b>{p.name}</b>{who}" ("{p.mrn}") was examined by me on "{date(&c.visit_date)}". "{says}</p>
                {c.remarks.map(|r| view! { <p>{r}</p> })}
            };
            (c.head, c.issued_day, body.into_any())
        }
        Letter::Referral(r) => {
            let to = [Some(r.to_name), r.specialty].into_iter().flatten().collect::<Vec<_>>().join(", ");
            let title = if r.urgency == "urgent" { "Referral letter (urgent)" } else { "Referral letter" };
            let body = view! {
                <h2>{title}</h2>
                <p>"To "<b>{to}</b></p>
                <p>"Please see "<b>{p.name}</b>{who}" ("{p.mrn}")."</p>
                <p><b>"Reason"</b>": "{r.reason}</p>
                {r.diagnosis.map(|d| view! { <p><b>"Diagnosis"</b>": "{d}</p> })}
                {(!p.allergies.is_empty()).then(|| view! { <p><b>"Allergies"</b>": "{p.allergies}</p> })}
                <p>"Thank you for seeing this patient."</p>
            };
            (r.head, r.issued_day, body.into_any())
        }
    };
    let doctor = head.doctor.clone();
    view! {
        <article class="rx-print rx-letter" aria-hidden="true">
            {print_head(head)}
            {body}
            <footer><span>"Date: "{date(&day)}</span><span>"Signature"<br/>{doctor}</span></footer>
        </article>
    }
}
