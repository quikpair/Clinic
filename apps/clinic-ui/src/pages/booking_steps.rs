//! Settings › Booking steps (mock-up docs/mockups/booking-steps.html, port step 13): what patients are asked when they
//! book online or on WhatsApp. A draft is kept; Publish makes it live.

use super::settings::{Sheet, get_str, loading, opts, save, select, text, text_with, tick};
use super::stock::get;
use crate::api::q;
use clinicflow_domain::Paise;
use clinicflow_domain::booking_steps::{self as rules, Block, HOLD_MINUTES, Steps};
use clinicflow_ui_kit::{Badge, ErrorNote, Icon, parse_rupees};
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize)]
struct Live {
    steps: Steps,
    #[serde(default)]
    version_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct Form {
    own: bool,
    draft: Steps,
    live: Live,
    changed: bool,
}

#[derive(Clone, Debug, Deserialize)]
struct Clinic {
    id: String,
    name: String,
}

#[derive(Clone, Debug, Deserialize)]
struct Number {
    number: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct State {
    form: Form,
    clinics: Vec<Clinic>,
    company: bool,
    numbers: Vec<Number>,
    can_pay: bool,
}

const KINDS: [(&str, &str); 8] = [
    ("specialty", "Speciality"),
    ("doctor", "Doctor"),
    ("date", "Day"),
    ("time", "Time"),
    ("patient", "Patient"),
    ("question", "Question"),
    ("consent", "Consent"),
    ("payment", "Payment"),
];
const ANSWERS: [(&str, &str); 6] = [
    ("text", "Words"),
    ("number", "Number"),
    ("date", "Date"),
    ("yes_no", "Yes or no"),
    ("single_choice", "One of a list"),
    ("multi_choice", "Several of a list"),
];

fn name_of(kind: &str) -> &'static str {
    KINDS.iter().find(|k| k.0 == kind).map(|k| k.1).unwrap_or("Step")
}

fn about(b: &Block) -> String {
    match b.kind.as_str() {
        "patient" if b.name_only => "Only the name of someone new".into(),
        "patient" => "Name, age and gender of someone new".into(),
        "doctor" if b.skip_if_one => "Not asked when there is only one".into(),
        "date" => format!("Next {} days", b.days_ahead.unwrap_or(14)),
        "time" => match b.mode.as_str() {
            "next_available" => "Offers the first free times",
            "request" => "Patient asks for a part of the day, staff give the time",
            _ => "Patient picks a time",
        }
        .into(),
        "question" => {
            let how = ANSWERS.iter().find(|a| a.0 == b.answer).map(|a| a.1.to_lowercase()).unwrap_or_default();
            format!("{} ({how}{})", b.text, if b.required { "" } else { ", can be skipped" })
        }
        "consent" => rules::clip(&b.text, 90),
        "payment" => {
            let what = match b.amount.as_str() {
                "fixed" => Paise(b.value.unwrap_or(0)).to_string(),
                "percent" => format!("{}% of the doctor's fee", b.value.unwrap_or(0)),
                _ => "Doctor's fee".into(),
            };
            let when = if b.required {
                format!("before the booking is confirmed, {} minutes to pay", b.hold_minutes.unwrap_or(HOLD_MINUTES))
            } else {
                "if they like".into()
            };
            format!("{what}, {when}")
        }
        _ => String::new(),
    }
}

#[component]
pub fn BookingStepsPart() -> impl IntoView {
    let state = RwSignal::new(None::<State>);
    let steps = RwSignal::new(Steps::default());
    let after = RwSignal::new(json!({}));
    let clinic = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let said = RwSignal::new(None::<&'static str>);
    let dirty = RwSignal::new(false);
    let editing = RwSignal::new(None::<usize>);

    let show = move |s: &State| {
        let c = &s.form.draft.confirmation;
        after.set(json!({"view_booking": c.view_booking, "clinic_details": c.clinic_details, "note": c.note}));
        steps.set(s.form.draft.clone());
        dirty.set(false);
    };
    Effect::new(move |_| {
        if let Some(s) = state.get() {
            show(&s);
        }
    });
    get("/admin/booking-steps".into(), state, error);
    // A clinic administrator starts at their first clinic.
    Effect::new(move |_| {
        if let Some(s) = state.get()
            && !s.company
            && clinic.get_untracked().is_empty()
            && let Some(c) = s.clinics.first()
        {
            clinic.set(c.id.clone());
        }
    });
    let pick = move |ev| {
        clinic.set(event_target_value(&ev));
        said.set(None);
        get(format!("/admin/booking-steps?clinic={}", q(&clinic.get_untracked())), state, error);
    };
    let took = move |v: Value| {
        if let Ok(s) = serde_json::from_value::<State>(v) {
            state.set(Some(s));
        }
    };
    let keep = move |publish: bool| {
        let mut s = steps.get_untracked();
        s.confirmation = serde_json::from_value(after.get_untracked()).unwrap_or_default();
        said.set(None);
        save("/admin/booking-steps".into(), json!({"clinic": clinic.get_untracked(), "steps": s, "publish": publish}), busy, error, move |v| {
            took(v);
            said.set(Some(if publish { "Published. New bookings use these steps." } else { "Draft saved. Patients still see the published steps." }));
        });
    };
    let change = move |f: &dyn Fn(&mut Vec<Block>)| {
        steps.update(|s| f(&mut s.blocks));
        dirty.set(true);
        said.set(None);
    };
    let add = move |ev| {
        let kind = event_target_value(&ev);
        if kind.is_empty() {
            return;
        }
        let mut at = 0;
        change(&|b| {
            let new = rules::fresh(&kind, b);
            // Payment stays last.
            let i = if kind != "payment" && b.last().is_some_and(|x| x.kind == "payment") { b.len() - 1 } else { b.len() };
            b.insert(i, new);
        });
        steps.with_untracked(|s| at = s.blocks.len() - if kind != "payment" && s.blocks.last().is_some_and(|x| x.kind == "payment") { 2 } else { 1 });
        if matches!(kind.as_str(), "question" | "consent" | "payment") {
            editing.set(Some(at));
        }
    };
    let start = move |ev| {
        let name = event_target_value(&ev);
        if !name.is_empty() {
            change(&|b| *b = rules::preset(&name));
        }
    };
    view! {
        <ErrorNote error=error/>
        {move || match state.get() {
            None => loading(),
            Some(s) => {
                let own = s.form.own;
                let company = s.company;
                let live = if s.form.live.version_id.is_some() { "Published" } else { "Built-in steps in use" };
                let changed = s.form.changed;
                let same = s.form.live.steps == s.form.draft;
                view! {
                    <div class="panel">
                        <div class="section">
                            <div class="spread">
                                <span class="section-title">"Booking steps"</span>
                                {if changed && !same { view! { <Badge tone="warn">"Draft not published"</Badge> }.into_any() } else { view! { <Badge tone="ok">{live}</Badge> }.into_any() }}
                            </div>
                            <p class="muted">"What patients are asked when they book online or on WhatsApp."</p>
                            {(s.clinics.len() > 1 || !company).then(|| view! {
                                <div class="field"><label for="bs-clinic">"Used at"</label>
                                    <select id="bs-clinic" class="input" on:change=pick>
                                        {company.then(|| view! { <option value="">"All clinics"</option> })}
                                        {s.clinics.iter().map(|c| { let on = c.id == clinic.get_untracked(); view! { <option value=c.id.clone() selected=on>{format!("{} only", c.name)}</option> } }).collect_view()}
                                    </select>
                                </div>
                            })}
                            {(!own && !clinic.get_untracked().is_empty()).then(|| view! { <p class="muted small">"This clinic uses the company's steps. Saving here gives it steps of its own."</p> })}
                        </div>
                        <ol class="list plain-list">
                            {move || {
                                let blocks = steps.with(|s| s.blocks.clone());
                                let n = blocks.len();
                                blocks.into_iter().enumerate().map(|(i, b)| {
                                    let what = name_of(&b.kind);
                                    let has_more = b.kind != "specialty";
                                    view! {
                                        <li class="li step-li">
                                            <span class="grow"><strong>{format!("{}. {what}", i + 1)}</strong><div class="sub">{about(&b)}</div></span>
                                            <span class="row">
                                                <button class="btn small ghost" aria-label=format!("Move {what} up") disabled=i == 0 on:click=move |_| change(&|b| b.swap(i, i - 1))>"Up"</button>
                                                <button class="btn small ghost" aria-label=format!("Move {what} down") disabled=i + 1 == n on:click=move |_| change(&|b| b.swap(i, i + 1))>"Down"</button>
                                                {has_more.then(|| view! { <button class="btn small" on:click=move |_| editing.set(Some(i))>"Edit"</button> })}
                                                <button class="btn icon ghost" aria-label=format!("Remove {what}") on:click=move |_| change(&|b| { b.remove(i); })><Icon name="close"/></button>
                                            </span>
                                        </li>
                                    }
                                }).collect_view()
                            }}
                        </ol>
                        <div class="section two">
                            <div class="field"><label for="bs-add">"Add a step"</label>
                                <select id="bs-add" class="input" prop:value=move || { steps.track(); "" } on:change=add>
                                    <option value="">"Choose"</option>
                                    {move || steps.with(|s| KINDS.iter().filter(|k| k.0 == "question" || rules::find(&s.blocks, k.0).is_none()).map(|k| view! { <option value=k.0>{k.1}</option> }).collect_view())}
                                </select></div>
                            <div class="field"><label for="bs-start">"Or start from"</label>
                                <select id="bs-start" class="input" prop:value=move || { steps.track(); "" } on:change=start>
                                    <option value="">"Choose"</option>
                                    <option value="simple">"Simple: doctor, day, time, patient"</option>
                                    <option value="quick">"Quick: first free time"</option>
                                    <option value="detailed">"Detailed: with questions and consent"</option>
                                </select></div>
                        </div>
                        {(!s.can_pay).then(|| view! { <p class="section muted small">"To ask for payment while booking, set up Online payment first."</p> })}
                    </div>
                    <div class="panel"><div class="section" on:input=move |_| dirty.set(true) on:change=move |_| dirty.set(true)>
                        <span class="section-title">"After booking"</span>
                        {tick("Link to see the booking", after, "view_booking")}
                        {tick("Clinic address and phone", after, "clinic_details")}
                        {text_with("Note to the patient", after, "note", "text", "Please bring old reports.", Signal::derive(|| false))}
                    </div></div>
                    <div class="row">
                        <button class="btn" disabled=move || busy.get() on:click=move |_| keep(false)>"Save draft"</button>
                        <button class="btn primary" disabled=move || busy.get() on:click=move |_| keep(true)>"Publish"</button>
                        {(own && !clinic.get_untracked().is_empty() && company).then(|| view! {
                            <button class="btn ghost" disabled=move || busy.get() on:click=move |_| save("/admin/booking-steps/remove".into(), json!({"clinic": clinic.get_untracked()}), busy, error, move |v| { took(v); said.set(Some("This clinic uses the company's steps again.")); })>"Use the company's steps"</button>
                        })}
                        {move || dirty.get().then(|| view! { <span class="muted small">"Not saved yet"</span> })}
                        <span role="status">{move || said.get()}</span>
                    </div>
                    {(!s.numbers.is_empty()).then(|| view! {
                        <div class="panel">
                            <div class="section"><span class="section-title">"On WhatsApp"</span>
                                <p class="muted small">"The steps open as a form inside WhatsApp. Until the form is ready, they are asked one by one in the chat."</p></div>
                            <div class="list">{s.numbers.iter().map(|n| {
                                let (tone, t) = match n.status.as_deref() { Some("published") => ("ok", "Form ready"), Some("failed") => ("bad", "Refused by WhatsApp"), Some("pending") => ("info", "On its way"), _ => ("", "Asked in the chat") };
                                view! {
                                    <div class="li">
                                        <span class="grow"><strong>{n.number.clone()}</strong>{n.error.clone().map(|e| view! { <div class="sub">{e}</div> })}</span>
                                        <Badge tone=tone>{t}</Badge>
                                        {(n.status.as_deref() == Some("failed")).then(|| view! {
                                            <button class="btn small" disabled=move || busy.get() on:click=move |_| save("/admin/booking-steps/forms".into(), json!({"clinic": clinic.get_untracked()}), busy, error, took)>"Try again"</button>
                                        })}
                                    </div>
                                }
                            }).collect_view()}</div>
                        </div>
                    })}
                }.into_any()
            }
        }}
        {move || editing.get().and_then(|i| steps.with_untracked(|s| s.blocks.get(i).cloned()).map(|b| (i, b))).map(|(i, b)| view! {
            <Edit block=b on_done=Callback::new(move |new: Option<Block>| {
                if let Some(n) = new {
                    change(&|b| if let Some(x) = b.get_mut(i) { *x = n.clone() });
                }
                set_timeout(move || editing.set(None), std::time::Duration::ZERO);
            })/>
        })}
    }
}

#[component]
fn Edit(block: Block, on_done: Callback<Option<Block>>) -> impl IntoView {
    let kind = block.kind.clone();
    let amount = match block.amount.as_str() {
        "fixed" => block.value.map(|v| format!("{}.{:02}", v / 100, v % 100)).unwrap_or_default(),
        _ => block.value.map(|v| v.to_string()).unwrap_or_default(),
    };
    let f = RwSignal::new(json!({
        "name_only": if block.name_only { "yes" } else { "no" }, "skip_if_one": block.skip_if_one, "days": block.days_ahead.unwrap_or(14).to_string(),
        "mode": block.mode, "text": block.text, "answer": block.answer, "options": block.options.join("\n"), "required": block.required,
        "help": block.help, "link": block.link, "amount": block.amount, "value": amount, "hold": block.hold_minutes.unwrap_or(HOLD_MINUTES).to_string(),
        "first": if block.required { "yes" } else { "no" },
    }));
    let error = RwSignal::new(None::<String>);
    let was = StoredValue::new(block);
    let keep = move |_| {
        let mut b = was.get_value();
        let on = |k: &str| f.with_untracked(|f| f[k].as_bool().unwrap_or(false));
        let number = |k: &str| get_str(f, k).trim().parse::<i64>().ok();
        match b.kind.as_str() {
            "patient" => b.name_only = get_str(f, "name_only") == "yes",
            "doctor" => b.skip_if_one = on("skip_if_one"),
            "date" => b.days_ahead = number("days"),
            "time" => b.mode = get_str(f, "mode"),
            "consent" => {
                b.text = get_str(f, "text").trim().to_owned();
                b.link = get_str(f, "link").trim().to_owned();
            }
            "question" => {
                b.text = get_str(f, "text").trim().to_owned();
                b.help = get_str(f, "help").trim().to_owned();
                b.answer = get_str(f, "answer");
                b.required = on("required");
                b.options = if b.answer.ends_with("choice") {
                    get_str(f, "options").lines().map(|o| o.trim().to_owned()).filter(|o| !o.is_empty()).collect()
                } else {
                    vec![]
                };
            }
            _ => {
                b.amount = get_str(f, "amount");
                b.required = get_str(f, "first") == "yes";
                b.hold_minutes = number("hold");
                b.value = match b.amount.as_str() {
                    "fixed" => parse_rupees(&get_str(f, "value")),
                    "percent" => number("value"),
                    _ => None,
                };
            }
        }
        // The same rules as when it is published, on this step alone.
        let mut all = rules::built_in();
        all.blocks.retain(|x| x.kind != b.kind);
        let at = match b.kind.as_str() {
            "patient" | "doctor" => 0,
            "date" => 2,
            _ => all.blocks.len(),
        };
        all.blocks.insert(at.min(all.blocks.len()), b.clone());
        match rules::check(&all) {
            Err(e) if !matches!(b.kind.as_str(), "patient" | "doctor" | "time") => error.set(Some(e)),
            _ => on_done.run(Some(b)),
        }
    };
    let body = match kind.as_str() {
        "patient" => select("Ask about someone new", f, "name_only", opts(&[("no", "Name, age and gender"), ("yes", "Only the name")])).into_any(),
        "doctor" => tick("Do not ask when there is only one doctor", f, "skip_if_one").into_any(),
        "date" => text_with("How many days ahead can be booked", f, "days", "number", "", Signal::derive(|| false)).into_any(),
        "time" => select(
            "How the time is picked",
            f,
            "mode",
            opts(&[("choose", "Patient picks a time"), ("next_available", "Offer the first free times"), ("request", "Staff give the time")]),
        )
        .into_any(),
        "consent" => view! {
            <label class="field"><span>"What the patient agrees to"</span>
                <textarea class="input" rows="4" prop:value=move || get_str(f, "text") on:input=move |ev| f.update(|f| f["text"] = json!(event_target_value(&ev)))></textarea></label>
            {text_with("Link to read more", f, "link", "url", "https://", Signal::derive(|| false))}
        }
        .into_any(),
        "question" => view! {
            {text("Question", f, "text")}
            {select("Answer", f, "answer", opts(&ANSWERS))}
            <Show when=move || get_str(f, "answer").ends_with("choice")>
                <label class="field"><span>"Choices, one on each line"</span>
                    <textarea class="input" rows="5" prop:value=move || get_str(f, "options") on:input=move |ev| f.update(|f| f["options"] = json!(event_target_value(&ev)))></textarea></label>
            </Show>
            {text("Help under the question", f, "help")}
            {tick("Must be answered", f, "required")}
        }
        .into_any(),
        _ => view! {
            {select("How much", f, "amount", opts(&[("fee", "The doctor's fee"), ("fixed", "A fixed amount"), ("percent", "A part of the fee")]))}
            <Show when=move || get_str(f, "amount") == "fixed">{text("Amount in rupees", f, "value")}</Show>
            <Show when=move || get_str(f, "amount") == "percent">{text("Percent of the fee", f, "value")}</Show>
            {select("When", f, "first", opts(&[("yes", "Before the booking is confirmed"), ("no", "If the patient likes, after booking")]))}
            <Show when=move || get_str(f, "first") == "yes">
                {text("Minutes to pay (15 to 120)", f, "hold")}
                <p class="muted small">"The time is kept for the patient meanwhile. If the money does not come, the time is given back."</p>
            </Show>
        }
        .into_any(),
    };
    view! {
        <Sheet title=name_of(&kind) on_close=Callback::new(move |_| on_done.run(None))>
            <div class="sheet-body">{body}<ErrorNote error=error/></div>
            <div class="sheet-foot"><button class="btn primary" on:click=keep>"Keep"</button></div>
        </Sheet>
    }
}
