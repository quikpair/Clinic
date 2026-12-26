//! Tasks (mock-up docs/mockups/tasks-kiosk-portal-operations.html): what staff ask each other to do. A task is for one
//! person, or for everyone with a role at the clinic; the first to press Done closes it.

use super::patients::Card;
use super::settings::{get_str, loading, save, select};
use super::stock::get;
use crate::api::{self, Data, q};
use crate::app::{Ctx, Nav, Page, pages_for};
use crate::util::{ago_text, day_text, now_ms, today_iso};
use clinicflow_ui_kit::{Badge, Chips, Empty, ErrorNote, Icon};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Task {
    id: String,
    title: String,
    patient_id: Option<String>,
    patient_name: Option<String>,
    owner_name: Option<String>,
    team: Option<String>,
    due_on: Option<String>,
    from_name: Option<String>,
    done_by: Option<String>,
    completed_at: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Choice {
    id: String,
    name: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Choices {
    teams: Vec<Choice>,
    people: Vec<Choice>,
}

#[derive(Clone, Debug, Deserialize)]
struct OptionsReply {
    data: Choices,
    patients: bool,
}

fn due_words(due: Option<&str>) -> String {
    match due {
        None => "no date".into(),
        Some(d) if d == today_iso() => "due today".into(),
        Some(d) if d == day_from_today(1) => "due tomorrow".into(),
        Some(d) if d == day_from_today(-1) => "due yesterday".into(),
        Some(d) => format!("due {}", day_text(d)),
    }
}

/// `YYYY-MM-DD` some days from now, in India time.
fn day_from_today(n: i64) -> String {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64((now_ms() + 19_800_000 + n * 86_400_000) as f64));
    format!("{:04}-{:02}-{:02}", d.get_utc_full_year(), d.get_utc_month() + 1, d.get_utc_date())
}

#[component]
pub fn Tasks() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let nav = expect_context::<Nav>();
    let see_patients = ctx.session.with_untracked(|s| s.as_ref().is_some_and(|s| pages_for(s).contains(&Page::Patients)));
    let show = RwSignal::new("mine".to_string());
    let list = RwSignal::new(None::<Vec<Task>>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let adding = RwSignal::new(false);
    let load = move || {
        let which = show.get_untracked();
        spawn_local(async move {
            let r = api::get::<Data<Vec<Task>>>(&format!("/tasks?show={which}")).await;
            if show.try_get_untracked().as_ref() != Some(&which) {
                return;
            }
            match r {
                Ok(d) => list.set(Some(d.data)),
                Err(e) => {
                    ctx.check(&e);
                    error.set(Some(e));
                }
            }
        });
    };
    Effect::new(move |_| {
        show.track();
        list.set(None);
        load();
    });
    crate::live::refresh(&["tasks"], 120, load);
    let done = move |id: String| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            if let Err(e) = api::post::<Value>(&format!("/tasks/{id}/done"), json!({})).await {
                error.set(Some(e));
            }
            busy.set(false);
            load();
        });
    };
    let heading = move || {
        let v = list.get().unwrap_or_default();
        let late = v.iter().filter(|t| t.due_on.as_ref().is_some_and(|d| *d < today_iso())).count();
        match (show.get().as_str(), late) {
            ("done", _) => "Done".to_owned(),
            (_, 0) => format!("{} open", v.len()),
            _ => format!("{} open, {late} late", v.len()),
        }
    };
    view! {
        <div class="page tasks">
            <div class="panel task-list">
                <div class="section">
                    <div class="spread"><span class="section-title" aria-live="polite">{heading}</span>
                        <button class="btn primary task-add" on:click=move |_| adding.update(|a| *a = !*a)>{move || if adding.get() { "Close".into_any() } else { view! { <Icon name="plus"/>"New task" }.into_any() }}</button></div>
                    <Chips options=[("mine", "Mine"), ("given", "Given by me"), ("done", "Done")].map(|(a, b)| (a.to_owned(), b.to_owned())).to_vec() selected=show label="Which tasks"/>
                    <ErrorNote error=error/>
                </div>
                {move || match list.get() {
                    None => loading(),
                    Some(v) if v.is_empty() => {
                        let (title, hint) = match show.get_untracked().as_str() {
                            "given" => ("Nothing open", "Tasks you give others show here until they are done."),
                            "done" => ("Nothing done yet", ""),
                            _ => ("Nothing to do", "Tasks for you or your team show here."),
                        };
                        view! { <Empty title=title hint=hint/> }.into_any()
                    }
                    Some(v) => view! { <div class="list">{v.into_iter().map(|t| {
                        let id = t.id.clone();
                        let open = t.completed_at.is_none();
                        let today = today_iso();
                        let badge = t.due_on.clone().filter(|_| open).and_then(|d| if d < today { Some(("bad", "Late")) } else if d == today { Some(("warn", "Today")) } else { None });
                        let from = t.from_name.clone().map(|f| format!("from {f}"));
                        let to = t.team.clone().or(t.owner_name.clone()).map(|o| format!("for {o}"));
                        let when = match (&t.done_by, t.completed_at) {
                            (Some(by), Some(at)) => format!("done by {by}, {}", ago_text(at)),
                            _ => due_words(t.due_on.as_deref()),
                        };
                        // Mine: who asked. Given by me: whose it is. A task for a team says so in both.
                        let who = if show.get_untracked() == "given" || (t.team.is_some() && open) { to } else { from };
                        let rest = [who, Some(when)].into_iter().flatten().collect::<Vec<_>>().join(", ");
                        let patient = t.patient_name.clone().map(|n| match t.patient_id.clone().filter(|_| see_patients) {
                            Some(p) => view! { <button class="linky" on:click=move |_| { nav.patient.set(Some(p.clone())); nav.page.set(Page::Patients); }>{n}</button>", " }.into_any(),
                            None => view! { {n}", " }.into_any(),
                        });
                        view! {
                            <div class="li">
                                <span class="grow"><strong>{t.title}</strong><div class="sub">{patient}{rest}</div></span>
                                {badge.map(|(tone, w)| view! { <Badge tone=tone>{w}</Badge> })}
                                {open.then(|| view! { <button class="btn small" disabled=move || busy.get() on:click=move |_| done(id.clone())>"Done"</button> })}
                            </div>
                        }
                    }).collect_view()}</div> }.into_any(),
                }}
            </div>
            <div class="panel task-new" class:open=move || adding.get()>
                <div class="section"><span class="section-title">"New task"</span>
                    <TaskForm patient=None added=Callback::new(move |()| { adding.set(false); load(); })/></div>
            </div>
        </div>
    }
}

/// `patient`: the task is about them (id, name); None lets staff look one up.
#[component]
pub fn TaskForm(patient: Option<(String, String)>, added: Callback<()>) -> impl IntoView {
    let fixed = patient.is_some();
    let who = RwSignal::new(patient);
    let choices = RwSignal::new(None::<Choices>);
    let may_find = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let said = RwSignal::new(false);
    let title = RwSignal::new(String::new());
    // A team's role, or "person".
    let to = RwSignal::new(String::new());
    let form = RwSignal::new(json!({"person": "", "day": ""}));
    let when = RwSignal::new("today".to_string());
    spawn_local(async move {
        match api::get::<OptionsReply>("/tasks/options").await {
            Ok(o) => {
                to.set(o.data.teams.iter().find(|t| t.id == "receptionist").map(|t| t.id.clone()).unwrap_or_else(|| "person".into()));
                may_find.set(o.patients);
                choices.set(Some(o.data));
            }
            Err(e) => error.set(Some(e)),
        }
    });
    let add = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let person = to.get_untracked() == "person";
        let due = match when.get_untracked().as_str() {
            "today" => Some(today_iso()),
            "tomorrow" => Some(day_from_today(1)),
            "pick" => match get_str(form, "day") {
                d if d.is_empty() => return error.set(Some("Pick a day".into())),
                d => Some(d),
            },
            _ => None,
        };
        let body = json!({
            "title": title.get_untracked(), "patient_id": who.get_untracked().map(|p| p.0), "due_on": due,
            "user_id": person.then(|| get_str(form, "person")), "role": (!person).then(|| to.get_untracked()),
        });
        said.set(false);
        save("/tasks".into(), body, busy, error, move |_| {
            title.set(String::new());
            if !fixed {
                who.set(None);
            }
            said.set(true);
            added.run(());
        });
    };
    view! {
        <form class="task-form" on:submit=add>
            <label class="field"><span class="label">"What needs doing"</span>
                <input class="input" maxlength="200" required prop:value=move || title.get() on:input=move |ev| { said.set(false); title.set(event_target_value(&ev)) }/></label>
            {move || (fixed || may_find.get()).then(|| view! { <PatientPick who=who fixed=fixed/> })}
            {move || choices.get().map(|c| {
                let main = ["receptionist", "nurse"];
                let mut chips: Vec<(String, String)> = c.teams.iter().filter(|t| main.contains(&t.id.as_str())).map(|t| (t.id.clone(), t.name.clone())).collect();
                let others: Vec<Choice> = c.teams.iter().filter(|t| !main.contains(&t.id.as_str())).cloned().collect();
                let ids: Vec<String> = others.iter().map(|t| t.id.clone()).collect();
                let team = Memo::new(move |_| ids.contains(&to.get()));
                if !others.is_empty() {
                    chips.push((others[0].id.clone(), "Another team".into()));
                }
                chips.push(("person".into(), "A person".into()));
                let last = others.first().map(|t| t.id.clone()).unwrap_or_default();
                let people: Vec<(String, String)> = std::iter::once((String::new(), "Choose".to_owned())).chain(c.people.into_iter().map(|p| (p.id, p.name))).collect();
                view! {
                    <div class="field"><span class="label">"Who does it"</span>
                        <div class="chips" role="radiogroup" aria-label="Who does it">{chips.into_iter().map(|(id, name)| {
                            let another = !id.is_empty() && id == last;
                            let id2 = id.clone();
                            let on = Memo::new(move |_| if another { team.get() } else { to.get() == id });
                            view! { <button type="button" class="chip" role="radio" class:on=move || on.get() aria-checked=move || on.get().to_string() on:click=move |_| to.set(id2.clone())>{name}</button> }
                        }).collect_view()}</div></div>
                    {move || team.get().then(|| {
                        let others = others.clone();
                        view! { <select class="input" aria-label="Which team" on:change=move |ev| to.set(event_target_value(&ev))>
                            {others.into_iter().map(|t| { let i = t.id.clone(); view! { <option value=t.id selected=move || to.get() == i>{t.name}</option> } }).collect_view()}
                        </select> }
                    })}
                    {move || (to.get() == "person").then(|| select("Person", form, "person", people.clone()))}
                }
            })}
            <div class="field"><span class="label">"By when"</span>
                <Chips options=[("today", "Today"), ("tomorrow", "Tomorrow"), ("pick", "Pick a day"), ("none", "No date")].map(|(a, b)| (a.to_owned(), b.to_owned())).to_vec() selected=when label="By when"/></div>
            {move || (when.get() == "pick").then(|| view! {
                <input class="input" type="date" aria-label="Day" min=today_iso() prop:value=move || get_str(form, "day") on:input=move |ev| form.update(|f| f["day"] = json!(event_target_value(&ev)))/>
            })}
            <ErrorNote error=error/>
            {move || said.get().then(|| view! { <p class="note ok" role="status">"Task added."</p> })}
            <button class="btn primary" type="submit" disabled=move || busy.get() || title.get().trim().is_empty()>"Add task"</button>
        </form>
    }
}

/// "Patient (if any)": type a phone or a name, then press the one meant.
#[component]
fn PatientPick(who: RwSignal<Option<(String, String)>>, fixed: bool) -> impl IntoView {
    let term = RwSignal::new(String::new());
    let found = RwSignal::new(None::<Vec<Card>>);
    let error = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        let t = term.get();
        if t.trim().chars().count() < 3 {
            found.set(None);
        } else {
            get(format!("/patients?q={}", q(t.trim())), found, error);
        }
    });
    view! {
        <div class="field">
            <span class="label">"Patient (if any)"</span>
            {move || match who.get() {
                Some((_, name)) => view! { <div class="tags"><span class="tag">{name}{(!fixed).then(|| view! { <button type="button" class="tag-x" aria-label="Remove the patient" on:click=move |_| who.set(None)>"×"</button> })}</span></div> }.into_any(),
                None => view! {
                    <input class="input" type="search" placeholder="Phone or name" aria-label="Find a patient" prop:value=move || term.get() on:input=move |ev| term.set(event_target_value(&ev))/>
                    <ErrorNote error=error/>
                    {move || found.get().map(|v| if v.is_empty() {
                        view! { <span class="hint">"No patient found"</span> }.into_any()
                    } else {
                        view! { <div class="list task-found">{v.into_iter().take(5).map(|p| {
                            let pick = (p.id.clone(), p.name.clone());
                            view! { <button type="button" class="li" on:click=move |_| { who.set(Some(pick.clone())); term.set(String::new()); }>
                                <span class="grow"><strong>{p.name}</strong><div class="sub">{[Some(p.mrn), p.phone].into_iter().flatten().collect::<Vec<_>>().join(", ")}</div></span></button> }
                        }).collect_view()}</div> }.into_any()
                    })}
                }.into_any(),
            }}
        </div>
    }
}
