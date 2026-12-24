//! AI assistants (mock-up docs/mockups/ai-assistants.html, port step 16): the address to give one, tokens, what is
//! connected and what it did; and `/connect`, where a person allows one.

use super::settings::{loading, save, text, tick};
use super::stock::get;
use crate::api;
use crate::app::Ctx;
use crate::util::{ago, ago_text, day_text};
use clinicflow_ui_kit::{Badge, Empty, ErrorNote};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::json;

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Connection {
    id: String,
    user_id: String,
    user_name: String,
    name: String,
    personal: i64,
    may_write: i64,
    until: i64,
    last_used_at: Option<i64>,
    calls: i64,
    ended_at: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Shown {
    address: String,
    online: bool,
    everyone: bool,
    me: String,
    list: Vec<Connection>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Call {
    tool: String,
    status: i64,
    error: Option<String>,
    created_at: i64,
}

fn copy(t: String) {
    if let Some(w) = web_sys::window() {
        let _ = w.navigator().clipboard().write_text(&t);
    }
}

/// `create_bill` → "Create bill".
fn words(tool: &str) -> String {
    let t = tool.replace('_', " ");
    t[..1].to_uppercase() + &t[1..]
}

#[component]
pub fn AssistantsPart() -> impl IntoView {
    let data = RwSignal::new(None::<Shown>);
    let error = RwSignal::new(None::<String>);
    let load = move || get("/ai".into(), data, error);
    load();
    view! {
        <ErrorNote error=error/>
        {move || match data.get() {
            None => loading(),
            Some(d) => view! {
                <Connect address=d.address.clone() online=d.online made=Callback::new(move |_| load())/>
                <div class="panel">
                    {if d.list.is_empty() {
                        view! { <Empty title="No assistant is connected" hint="Once one is, you see here what it did and can stop it."/> }.into_any()
                    } else {
                        let (everyone, me) = (d.everyone, d.me);
                        view! { <div class="list" role="list">{d.list.into_iter().map(|c| {
                            let whose = everyone && c.user_id != me;
                            view! { <Row c=c whose=whose changed=Callback::new(move |_| load())/> }
                        }).collect_view()}</div> }.into_any()
                    }}
                </div>
            }.into_any(),
        }}
    }
}

#[component]
fn Connect(address: String, online: bool, made: Callback<()>) -> impl IntoView {
    let copied = RwSignal::new(false);
    let address = StoredValue::new(address);
    let form = RwSignal::new(json!({"name": "", "days": "90", "may_write": false}));
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let token = RwSignal::new(None::<String>);
    let make = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let mut b = form.get_untracked();
        b["days"] = json!(b["days"].as_str().and_then(|d| d.parse::<i64>().ok()).unwrap_or(90));
        save("/ai/tokens".into(), b, busy, error, move |v| {
            token.set(v["token"].as_str().map(str::to_owned));
        });
    };
    view! {
        <div class="panel">
            <div class="section">
                <span class="section-title">"Connect an assistant"</span>
                <p class="muted">"Claude, ChatGPT and others can look things up and do desk work in ClinicFlow for you. An assistant can do only what your own role allows. It never refunds, voids, deletes, writes prescriptions or messages patients by itself."</p>
                {if online {
                    view! {
                        <p>"Add a connector in the assistant's settings and give it this address:"</p>
                        <p class="mono key-text">{address.get_value()}</p>
                        <div><button class="btn small" on:click=move |_| { copy(address.get_value()); copied.set(true) }>{move || if copied.get() { "Copied" } else { "Copy address" }}</button></div>
                    }.into_any()
                } else {
                    view! { <p class="note-warn">"Assistants on the internet can reach ClinicFlow online, not this computer. An assistant on this computer can use "<span class="mono">{address.get_value()}</span>"."</p> }.into_any()
                }}
            </div>
            <details class="section">
                <summary>"My assistant asks for a token instead"</summary>
                {move || match token.get() {
                    Some(t) => {
                        let t2 = t.clone();
                        view! {
                            <div class="note-warn"><b>"Copy this token now. It is shown only once."</b><p class="mono key-text">{t}</p>
                                <div class="row"><button class="btn small" on:click=move |_| copy(t2.clone())>"Copy"</button>
                                <button class="btn small" on:click=move |_| { token.set(None); made.run(()) }>"I have copied it"</button></div></div>
                        }.into_any()
                    }
                    None => view! {
                        <form class="form-grid" on:submit=make>
                            {text("Which assistant is it for?", form, "name")}
                            <div class="field"><label for="ai-days">"Works for"</label>
                                <select id="ai-days" class="input" on:change=move |ev| form.update(|f| f["days"] = json!(event_target_value(&ev)))>
                                    {[("30", "30 days"), ("90", "90 days"), ("180", "6 months"), ("365", "1 year")].into_iter().map(|(v, l)| view! {
                                        <option value=v selected=move || form.with(|f| f["days"] == v)>{l}</option> }).collect_view()}
                                </select></div>
                            {tick("It may make changes, not only look", form, "may_write")}
                            <ErrorNote error=error/>
                            <div class="row-end"><button class="btn" disabled=move || busy.get()>"Make token"</button></div>
                        </form>
                    }.into_any(),
                }}
            </details>
        </div>
    }
}

#[component]
fn Row(c: Connection, whose: bool, changed: Callback<()>) -> impl IntoView {
    let id = StoredValue::new(c.id.clone());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let sure = RwSignal::new(false);
    let shown = RwSignal::new(false);
    let calls = RwSignal::new(None::<Vec<Call>>);
    let stop = move |_| save(format!("/ai/connections/{}/stop", id.get_value()), json!({}), busy, error, move |_| changed.run(()));
    let see = move |_| {
        shown.update(|s| *s = !*s);
        if shown.get_untracked() {
            get(format!("/ai/connections/{}/calls", id.get_value()), calls, error);
        }
    };
    let now = crate::util::now_ms();
    let over = c.ended_at.is_some() || c.until < now;
    let mut said = Vec::new();
    if whose {
        said.push(format!("Acts as {}.", c.user_name));
    }
    said.push(if c.may_write == 1 { "Looks and makes changes." } else { "Only looks." }.into());
    said.push(match c.last_used_at {
        Some(t) => format!("Used {}, {} time{}.", ago_text(t), c.calls, if c.calls == 1 { "" } else { "s" }),
        None => "Not used yet.".into(),
    });
    if c.personal == 1 && !over {
        said.push(format!(
            "Its token works until {}.",
            day_text(&clinicflow_domain::booking::add_days("1970-01-01", (c.until + 19_800_000) / 86_400_000).unwrap_or_default())
        ));
    }
    view! {
        <div class="li" role="listitem">
            <span class="grow"><strong>{c.name}</strong>" "{over.then(|| view! { <Badge tone="">"Ended"</Badge> })}
                <div class="sub">{said.join(" ")}</div>
                <ErrorNote error=error/>
            </span>
            <span class="row">
                <button class="btn small" aria-expanded=move || shown.get().to_string() on:click=see>"What it did"</button>
                {move || (!over).then(|| if sure.get() {
                    view! { <button class="btn small" on:click=move |_| sure.set(false)>"Keep"</button><button class="btn small danger" disabled=move || busy.get() on:click=stop>"Stop it"</button> }.into_any()
                } else {
                    view! { <button class="btn small" on:click=move |_| sure.set(true)>"Stop…"</button> }.into_any()
                })}
            </span>
        </div>
        {move || shown.get().then(|| view! { <div class="section">{move || match calls.get() {
            None => loading(),
            Some(l) if l.is_empty() => view! { <p class="muted">"Nothing yet."</p> }.into_any(),
            Some(l) => view! { <ul class="ai-calls">{l.into_iter().map(|k| view! {
                <li><span class="muted small">{ago(k.created_at)}</span>" "{words(&k.tool)}{(k.status >= 300).then(|| view! { <span class="muted">{format!(": refused. {}", k.error.unwrap_or_default())}</span> })}</li>
            }).collect_view()}</ul> }.into_any(),
        }}</div> })}
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Request {
    app: String,
    goes_to: String,
    wants_write: bool,
    user: String,
    company: String,
    not_allowed: Option<String>,
}

/// `/connect#request=…`: where an assistant sends the person.
#[component]
pub fn ConnectApp() -> impl IntoView {
    let session = RwSignal::new(None::<crate::model::Session>);
    provide_context(Ctx { session });
    // Kept in memory only, and out of the address bar.
    let hash = web_sys::window().and_then(|w| w.location().hash().ok()).unwrap_or_default();
    let request = web_sys::UrlSearchParams::new_with_str(hash.trim_start_matches('#')).ok().and_then(|p| p.get("request")).unwrap_or_default();
    if let Some(h) = web_sys::window().and_then(|w| w.history().ok()) {
        let _ = h.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/connect"));
    }
    let request = StoredValue::new(request);
    view! {
        <style>{clinicflow_ui_kit::CSS}</style>
        <div class="app">
            {move || match session.get() {
                None => view! { <super::login::Login/> }.into_any(),
                Some(_) => view! { <Consent request=request.get_value()/> }.into_any(),
            }}
        </div>
    }
}

#[component]
fn Consent(request: String) -> impl IntoView {
    let asked = RwSignal::new(None::<Request>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let write = RwSignal::new(false);
    let request = StoredValue::new(request);
    save("/ai/request".into(), json!({"request": request.get_value()}), busy, error, move |v| {
        asked.set(serde_json::from_value(v).ok());
    });
    let answer = move |yes: bool| {
        let path = if yes { "/ai/approve" } else { "/ai/deny" };
        save(path.into(), json!({"request": request.get_value(), "may_write": write.get_untracked()}), busy, error, move |v| {
            let go = v["go"].as_str().unwrap_or_default().to_owned();
            spawn_local(async move {
                // This sign-in was only for saying yes or no.
                let _ = api::post::<serde_json::Value>("/auth/logout", json!({})).await;
                api::set_token(None);
                if let Some(w) = web_sys::window() {
                    let _ = w.location().set_href(&go);
                }
            });
        });
    };
    view! {
        <div class="signin"><div class="signin-form"><div class="panel consent">
            {move || asked.get().map(|r| view! {
                <div class="section">
                    <h1>{format!("Let {} use ClinicFlow?", r.app)}</h1>
                    <p>"It will act as "<b>{r.user}</b>" at "<b>{r.company}</b>", and can do only what you can."</p>
                    {match r.not_allowed {
                        Some(why) => view! { <p class="note-warn">{why}". Ask your administrator to allow AI assistants for your role."</p> }.into_any(),
                        None => view! {
                            {r.wants_write.then(|| view! {
                                <div class="form-grid" role="radiogroup" aria-label="What it may do">
                                    <label class="check"><input type="radio" name="ai-may" checked=true on:change=move |_| write.set(false)/>"Only look things up"</label>
                                    <label class="check"><input type="radio" name="ai-may" on:change=move |_| write.set(true)/>"Also make changes: book, register, bill and record payments"</label>
                                </div>
                            })}
                            <p class="note-warn">"What it reads, patients' details included, goes to that assistant's company. Allow it only if your clinic agrees."</p>
                        }.into_any(),
                    }}
                    <p class="muted small">{format!("You go back to {}.", r.goes_to)}</p>
                </div>
            })}
            <div class="section">
                <ErrorNote error=error/>
                <div class="row-end">
                    <button class="btn" disabled=move || busy.get() || asked.with(|a| a.is_none()) on:click=move |_| answer(false)>"Don't allow"</button>
                    <button class="btn primary" disabled=move || busy.get() || asked.with(|a| a.as_ref().is_none_or(|a| a.not_allowed.is_some())) on:click=move |_| answer(true)>"Allow"</button>
                </div>
            </div>
        </div></div></div>
    }
}
