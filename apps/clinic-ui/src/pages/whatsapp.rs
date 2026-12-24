//! WhatsApp: the inbox (patients, the bot, replies from the phone app) and, for admins, connecting the number with
//! Meta's Embedded Signup — a new number, or the clinic's existing WhatsApp Business app (coexistence).

use crate::api::{self, Data};
use crate::app::Ctx;
use crate::model::{Conversation, Message, WaNumber, WaSession};
use crate::signup;
use crate::util::{ago, ago_text, clock, now_ms};
use clinicflow_ui_kit::{Badge, Chips, Empty, ErrorNote, Icon, initials};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

const DAY_MS: i64 = 24 * 3_600_000;

#[component]
pub fn WhatsApp(is_admin: bool) -> impl IntoView {
    let tab = RwSignal::new("inbox".to_owned());
    view! {
        <div class="wa-page">
            {is_admin.then(|| view! {
                <div class="subbar seg">
                    <Chips options=vec![("inbox".into(), "Inbox".into()), ("settings".into(), "Number".into())] selected=tab label="WhatsApp"/>
                </div>
            })}
            {move || if tab.get() == "settings" { view! { <Settings/> }.into_any() } else { view! { <Inbox/> }.into_any() }}
        </div>
    }
}

// ---------------------------------------------------------------- settings

#[component]
fn Settings() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let session = RwSignal::new(None::<WaSession>);
    let numbers = RwSignal::new(Vec::<WaNumber>::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let ok = RwSignal::new(None::<String>);

    let load = move || {
        spawn_local(async move {
            match api::get::<Data<Vec<WaNumber>>>("/whatsapp/numbers").await {
                Ok(n) => numbers.set(n.data),
                Err(e) => {
                    ctx.check(&e);
                    error.set(Some(e));
                }
            }
        })
    };
    load();
    spawn_local(async move {
        match api::get::<Data<WaSession>>("/whatsapp/session").await {
            Ok(Data { data: s }) => {
                // Load Facebook's SDK now, so the popup opens straight from the click.
                if s.driver == "meta"
                    && let Some(app) = s.app_id.clone()
                {
                    let v = s.graph_version.clone();
                    spawn_local(async move {
                        let _ = signup::load_sdk(&app, &v).await;
                    });
                }
                session.set(Some(s));
            }
            Err(e) => error.set(Some(e)),
        }
    });

    let connect = move |coexistence: bool| {
        let Some(s) = session.get() else { return };
        if busy.get() {
            return;
        }
        busy.set(true);
        error.set(None);
        ok.set(None);
        spawn_local(async move {
            let result = if s.driver == "meta" {
                match (s.app_id.as_deref(), s.config_id.as_deref()) {
                    (Some(app), Some(cfg)) => signup::embedded_signup(app, cfg, &s.graph_version, coexistence).await,
                    _ => Err("WhatsApp signup is not set up on the server yet (app id and configuration id).".into()),
                }
            } else {
                // Local / demo server: no Meta popup; the server's fake Meta finishes the same steps.
                Ok(Some(signup::SignupResult {
                    code: "demo".into(),
                    waba_id: format!("demo-{}", now_ms()),
                    phone_number_id: None,
                    business_id: None,
                    coexistence,
                }))
            };
            match result {
                Ok(Some(r)) => {
                    let body = json!({"code": r.code, "waba_id": r.waba_id, "phone_number_id": r.phone_number_id, "business_id": r.business_id, "coexistence": r.coexistence});
                    match api::post::<Data<WaNumber>>("/whatsapp/onboarding/complete", body).await {
                        Ok(n) => {
                            ok.set(Some(format!("Connected {}", n.data.display_phone_number)));
                            load();
                        }
                        Err(e) => error.set(Some(e)),
                    }
                }
                Ok(None) => error.set(Some("The Meta window was closed before the end. Nothing was connected.".into())),
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };

    let disconnect = move |id: String| {
        spawn_local(async move {
            match api::delete::<Value>(&format!("/whatsapp/numbers/{id}")).await {
                Ok(_) => load(),
                Err(e) => error.set(Some(e)),
            }
        })
    };

    view! {
        <div class="page narrow">
        <ErrorNote error=error/>
        {move || ok.get().map(|m| view! { <p class="note ok">{m}</p> })}
        {move || session.get().filter(|s| s.driver != "meta").map(|_| view! {
            <p class="note warn">"This server is in test mode: connecting uses a stand-in for Meta and no real messages are sent."</p>
        })}
        <div class="panel list">
            {move || {
                let list: Vec<WaNumber> = numbers.get().into_iter().filter(|n| n.is_active == 1).collect();
                if list.is_empty() {
                    return view! { <Empty title="No WhatsApp number connected" hint="Connect the number patients already message, or a new number for ClinicFlow."/> }.into_any();
                }
                list.into_iter().map(|n| {
                    let id = n.id.clone();
                    let coexist = n.onboarding_type == "coexistence";
                    view! {
                        <div class="li number">
                            <div class="grow">
                                <div class="row">
                                    <strong>{n.display_phone_number.clone()}</strong>
                                    {n.verified_name.clone().map(|v| view! { <span class="muted">{v}</span> })}
                                    {(n.provider == "quikpair").then(|| view! { <Badge tone="info">"Through Quikpair"</Badge> })}
                                    {if coexist { view! { <Badge tone="wa">"Also on the phone app"</Badge> }.into_any() } else { view! { <Badge tone="info">"ClinicFlow only"</Badge> }.into_any() }}
                                    {n.quality_rating.clone().map(|q| view! { <Badge tone=if q == "GREEN" { "ok" } else { "warn" }>{format!("Quality {}", q.to_lowercase())}</Badge> })}
                                </div>
                                <div class="sub">{format!("Connected {}", ago_text(n.connected_at))}</div>
                                {coexist.then(|| view! {
                                    <div class="sub">
                                        {match (n.history_synced_at, n.history_sync_requested_at, &n.sync_error) {
                                            (_, _, Some(e)) => format!("Old chats: {e}"),
                                            (Some(t), _, _) => format!("Old chats and contacts copied ({})", ago_text(t)),
                                            (None, Some(_), _) => "Copying old chats and contacts from the phone…".to_owned(),
                                            _ => "Old chats will be copied in a moment.".to_owned(),
                                        }}
                                        <br/>
                                        "Replies sent from the phone show in the inbox, and the bot keeps quiet in that chat for a few hours. Type #bot on the phone to hand a chat back."
                                    </div>
                                })}
                            </div>
                            <button class="btn small" on:click=move |_| disconnect(id.clone())>"Disconnect"</button>
                        </div>
                    }
                }).collect_view().into_any()
            }}
        </div>
        <div class="panel">
            <div class="section">
                <h2>"Connect WhatsApp"</h2>
                <p class="muted">"Meta opens a window. Sign in with the Facebook account that manages the clinic's business."</p>
            </div>
            <div class="section">
                <button class="btn wa" disabled=move || busy.get() || session.get().is_none_or(|s| !s.ready) on:click=move |_| connect(true)>
                    "Connect the WhatsApp Business app"
                </button>
                <p class="muted">"Keep using WhatsApp on the clinic phone. You scan a QR code with the app; the last six months of chats are copied in."</p>
            </div>
            <div class="section">
                <button class="btn" disabled=move || busy.get() || session.get().is_none_or(|s| !s.ready) on:click=move |_| connect(false)>
                    "Connect a new number"
                </button>
                <p class="muted">"For a number that is not on any WhatsApp app. It will be used only through ClinicFlow."</p>
            </div>
        </div>
        <QuikpairKey done=Callback::new(move |shown: String| { error.set(None); ok.set(Some(format!("Connected {shown}"))); load(); })/>
        {move || session.get().filter(|s| s.driver != "meta").and_then(|_| numbers.get().into_iter().find(|n| n.is_active == 1)).map(|n| view! { <TestChat number=n.id/> })}
        {move || numbers.get().iter().any(|n| n.is_active == 1).then(|| view! { <Templates/> })}
        </div>
    }
}

/// A number that is already connected in Quikpair: the clinic pastes an API key from there.
#[component]
fn QuikpairKey(done: Callback<String>) -> impl IntoView {
    let form = RwSignal::new(json!({"key": ""}));
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let go = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        super::settings::save("/whatsapp/quikpair".into(), form.get_untracked(), busy, error, move |v| {
            form.set(json!({"key": ""}));
            done.run(v["display_phone_number"].as_str().unwrap_or_default().to_owned());
        });
    };
    view! {
        <form class="panel" on:submit=go>
            <div class="section">
                <h2>"Connect through Quikpair"</h2>
                <p class="muted">"For a number that is already connected in Quikpair. Make an API key there and paste it here."</p>
                {super::settings::text_with("Quikpair API key", form, "key", "password", "", Signal::derive(move || busy.get()))}
                <ErrorNote error=error/>
                <div class="row-end"><button class="btn" disabled=move || busy.get() || form.with(|f| f["key"].as_str().is_none_or(|k| k.trim().is_empty()))>"Connect with Quikpair"</button></div>
            </div>
        </form>
    }
}

// ---------------------------------------------------------------- test chat

#[derive(Clone, Deserialize)]
struct Choice {
    id: String,
    title: String,
}

#[derive(Clone, Deserialize)]
struct Tested {
    messages: Vec<Message>,
    choices: Vec<Choice>,
}

/// Write as a patient and see what the bot answers. Only on a server in test mode.
#[component]
fn TestChat(number: String) -> impl IntoView {
    let number = StoredValue::new(number);
    let form = RwSignal::new(json!({"from": "919800000001", "name": ""}));
    let text = RwSignal::new(String::new());
    let chat = RwSignal::new(None::<Tested>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let say = move |words: String, tapped: Option<String>| {
        if busy.get_untracked() || words.trim().is_empty() {
            return;
        }
        let mut body = form.get_untracked();
        body["number_id"] = json!(number.get_value());
        body["text"] = json!(words);
        body["reply_id"] = json!(tapped);
        super::settings::save("/whatsapp/simulator".into(), body, busy, error, move |v| {
            text.set(String::new());
            chat.set(serde_json::from_value(v).ok());
        });
    };
    view! {
        <div class="panel test-chat">
            <div class="section">
                <h2>"Test chat"</h2>
                <p class="muted">"Write as a patient and see what the bot answers. Nothing is sent to a real phone."</p>
                <div class="fields">
                    {super::settings::text_with("Patient's phone", form, "from", "tel", "With the country code, digits only", Signal::derive(|| false))}
                    {super::settings::text("Name on WhatsApp", form, "name")}
                </div>
            </div>
            {move || chat.get().map(|c| view! {
                <div class="msgs">
                    {c.messages.iter().rev().take(12).rev().map(|m| view! {
                        <div class="bubble" class:out=m.direction == "out">
                            <div>{m.body.clone().unwrap_or_else(|| format!("[{}]", m.kind))}</div>
                            <div class="meta">{format!("{} {}", if m.direction == "out" { "Clinic" } else { "Patient" }, clock(m.created_at))}</div>
                        </div>
                    }).collect_view()}
                    {(!c.choices.is_empty()).then(|| view! {
                        <div class="row taps">
                            {c.choices.iter().map(|x| {
                                let x = x.clone();
                                let title = x.title.clone();
                                view! { <button type="button" class="btn small" disabled=move || busy.get() on:click=move |_| say(x.title.clone(), Some(x.id.clone()))>{title}</button> }
                            }).collect_view()}
                        </div>
                    })}
                </div>
            })}
            <ErrorNote error=error/>
            <form class="composer" on:submit=move |ev| { ev.prevent_default(); say(text.get_untracked(), None); }>
                <input class="input grow" placeholder="Write as the patient" aria-label="Message as the patient" prop:value=move || text.get() on:input=move |ev| text.set(event_target_value(&ev))/>
                <button class="btn wa" type="submit" disabled=move || busy.get()><Icon name="send"/>"Send"</button>
            </form>
        </div>
    }
}

// ---------------------------------------------------------------- templates

#[derive(Clone, Deserialize)]
struct TemplateRow {
    label: String,
    body: String,
    status: String,
    reason: Option<String>,
}

#[derive(Clone, Deserialize)]
struct TemplateList {
    rows: Vec<TemplateRow>,
    checked_at: Option<i64>,
    to_send: usize,
}

#[derive(Clone, Deserialize)]
struct Submitted {
    sent: usize,
    failed: Vec<String>,
}

/// "Invalid format" from Meta's `INVALID_FORMAT`.
fn plain(reason: &str) -> String {
    let r = reason.replace('_', " ").to_lowercase();
    let mut c = r.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// The approved wording Meta asks for before a clinic may write to a patient first.
#[component]
fn Templates() -> impl IntoView {
    let list = RwSignal::new(None::<TemplateList>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let done = RwSignal::new(None::<Submitted>);
    let open = RwSignal::new(None::<String>);
    super::stock::get("/whatsapp/templates".into(), list, error);
    let check = move |_| {
        done.set(None);
        super::settings::save("/whatsapp/templates/check".into(), json!({}), busy, error, move |_| {
            super::stock::get("/whatsapp/templates".into(), list, error)
        });
    };
    let submit = move |_| {
        done.set(None);
        super::settings::save("/whatsapp/templates".into(), json!({"portal": api::portal_link()}), busy, error, move |v| {
            done.set(serde_json::from_value(v).ok());
            super::stock::get("/whatsapp/templates".into(), list, error);
        });
    };
    view! {
        <div class="panel">
            <div class="section">
                <h2>"Message templates"</h2>
                <p class="muted">"Meta must approve the wording before ClinicFlow can write to a patient first. It usually takes a few minutes, sometimes a day."</p>
                <ErrorNote error=error/>
                {move || done.get().map(|d| view! {
                    {(d.sent > 0).then(|| view! { <p class="note ok">{format!("{} sent to Meta for approval.", d.sent)}</p> })}
                    {d.failed.iter().map(|f| view! { <p class="note bad">{f.clone()}</p> }).collect_view()}
                })}
                <div class="row-end">
                    {move || list.get().and_then(|l| l.checked_at).map(|t| view! { <span class="muted small">{format!("Checked {}", ago_text(t))}</span> })}
                    <button class="btn" disabled=move || busy.get() on:click=check>"Check again"</button>
                    {move || list.get().filter(|l| l.to_send != 0).map(|l| view! {
                        <button class="btn primary" disabled=move || busy.get() on:click=submit>{format!("Send {} for approval", l.to_send)}</button>
                    })}
                </div>
            </div>
            <div class="list">
                {move || list.get().map(|l| l.rows.into_iter().map(|r| {
                    let (tone, word) = match r.status.as_str() {
                        "approved" => ("ok", "Approved"),
                        "waiting" => ("info", "Waiting for Meta"),
                        "rejected" => ("bad", "Refused"),
                        "stopped" => ("warn", "Stopped by Meta"),
                        _ => ("", "Not sent yet"),
                    };
                    let label = r.label.clone();
                    let shown = r.label.clone();
                    let body = if r.body.is_empty() { "Meta writes this one itself: the code, and that it must not be shared.".to_owned() } else {
                        r.body.replace("{{1}}", "Ravi").replace("{{2}}", "24 Dec 2026, 10:30").replace("{{3}}", "your clinic")
                    };
                    view! {
                        <button type="button" class="li" aria-expanded=move || (open.get().as_ref() == Some(&shown)).to_string()
                            on:click=move |_| open.update(|o| *o = if o.as_ref() == Some(&label) { None } else { Some(label.clone()) })>
                            <span class="grow">
                                <strong>{r.label.clone()}</strong>
                                {r.reason.as_deref().map(|x| view! { <div class="sub">{format!("Meta says: {}", plain(x))}</div> })}
                                {
                                    let mine = r.label.clone();
                                    move || (open.get().as_ref() == Some(&mine)).then(|| view! { <div class="sub">{body.clone()}</div> })
                                }
                            </span>
                            <Badge tone=tone>{word}</Badge>
                        </button>
                    }
                }).collect_view())}
            </div>
        </div>
    }
}

// ---------------------------------------------------------------- inbox

#[derive(Clone, Deserialize)]
struct Thread {
    conversation: Conversation,
    data: Vec<Message>,
}

fn state_badge(c: &Conversation) -> (&'static str, &'static str) {
    if c.bot_paused_until.is_some_and(|t| t > now_ms()) {
        return ("wa", "Phone app");
    }
    match c.state.as_str() {
        "bot" => ("info", "Bot"),
        "human" => ("warn", "Staff"),
        _ => ("", "Closed"),
    }
}

#[component]
fn Inbox() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let filter = RwSignal::new(String::new());
    let convs = RwSignal::new(Vec::<Conversation>::new());
    let open = RwSignal::new(None::<String>);
    let thread = RwSignal::new(None::<Thread>);
    let text = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);

    let load_list = move || {
        spawn_local(async move {
            let f = filter.get_untracked();
            let path = if f.is_empty() { "/whatsapp/conversations".to_owned() } else { format!("/whatsapp/conversations?state={f}") };
            match api::get::<Data<Vec<Conversation>>>(&path).await {
                Ok(c) => convs.set(c.data),
                Err(e) => ctx.check(&e),
            }
        })
    };
    let load_thread = move || {
        if let Some(id) = open.get_untracked() {
            spawn_local(async move {
                if let Ok(t) = api::get::<Thread>(&format!("/whatsapp/conversations/{id}/messages")).await
                    && open.get_untracked().as_deref() == Some(t.conversation.id.as_str())
                {
                    thread.set(Some(t));
                }
            })
        }
    };
    Effect::new(move |_| {
        filter.track();
        load_list();
    });
    Effect::new(move |_| {
        open.track();
        thread.set(None);
        load_thread();
    });
    crate::live::refresh(&["whatsapp_conversations", "whatsapp_messages"], 30, move || {
        load_list();
        load_thread();
    });

    let send = move || {
        let Some(id) = open.get() else { return };
        let body = text.get();
        if body.trim().is_empty() {
            return;
        }
        error.set(None);
        spawn_local(async move {
            match api::post::<Value>(&format!("/whatsapp/conversations/{id}/reply"), json!({"text": body})).await {
                Ok(_) => {
                    text.set(String::new());
                    load_thread();
                }
                Err(e) => error.set(Some(e)),
            }
        })
    };
    let set_state = move |state: &'static str| {
        let Some(id) = open.get() else { return };
        spawn_local(async move {
            let _ = api::post::<Value>(&format!("/whatsapp/conversations/{id}/state"), json!({"state": state})).await;
            load_thread();
            load_list();
        })
    };

    view! {
        <div class="inbox" class:picked=move || open.get().is_some()>
            <section class="pane-list" aria-label="Chats">
                <div class="pane-head">
                    <Chips options=vec![("".into(), "All".into()), ("human".into(), "Needs reply".into()), ("bot".into(), "Bot".into()), ("closed".into(), "Closed".into())] selected=filter label="Show"/>
                </div>
                <div class="list">
                    {move || {
                        let list = convs.get();
                        if list.is_empty() {
                            return view! { <Empty title="No chats yet" hint="Messages from patients show here as they arrive."/> }.into_any();
                        }
                        list.into_iter().map(|c| {
                            let id = c.id.clone();
                            let id2 = c.id.clone();
                            let (tone, label) = state_badge(&c);
                            view! {
                                <button class="li conv" class:on=move || open.get().as_deref() == Some(id.as_str()) on:click=move |_| open.set(Some(id2.clone()))>
                                    <span class="avatar wa" aria-hidden="true">{initials(c.contact_name.as_deref().unwrap_or(&c.wa_id))}</span>
                                    <div class="grow">
                                        <div class="spread">
                                            <strong class="clip">{c.contact_name.clone().unwrap_or_else(|| format!("+{}", c.wa_id))}</strong>
                                            <span class="sub">{c.last_message_at.map(ago).unwrap_or_default()}</span>
                                        </div>
                                        <div class="sub clip">{c.last_message_preview.clone().unwrap_or_default()}</div>
                                        <div class="tags">
                                            <Badge tone=tone>{label}</Badge>
                                            {(c.unread > 0).then(|| view! { <Badge tone="bad">{format!("{} new", c.unread)}</Badge> })}
                                        </div>
                                    </div>
                                </button>
                            }
                        }).collect_view().into_any()
                    }}
                </div>
            </section>
            <section class="chat" aria-label="Chat">
                {move || match thread.get() {
                    None => view! { <Empty title="Pick a chat" hint="Replies go out from the clinic's WhatsApp number."/> }.into_any(),
                    Some(t) => {
                        let c = t.conversation.clone();
                        let window_open = c.last_inbound_at.is_some_and(|at| now_ms() - at < DAY_MS);
                        view! {
                            <div class="chat-head">
                                <button class="btn icon back" aria-label="Back to chats" on:click=move |_| open.set(None)><Icon name="back"/></button>
                                <span class="avatar wa" aria-hidden="true">{initials(c.contact_name.as_deref().unwrap_or(&c.wa_id))}</span>
                                <div class="grow">
                                    <strong class="clip">{c.contact_name.clone().unwrap_or_else(|| format!("+{}", c.wa_id))}</strong>
                                    <div class="muted small">{format!("+{}", c.wa_id)}</div>
                                </div>
                                <div class="row">
                                    {(c.state != "human").then(|| view! { <button class="btn small" on:click=move |_| set_state("human")>"Take over"</button> })}
                                    {(c.state != "bot").then(|| view! { <button class="btn small" on:click=move |_| set_state("bot")>"Give to bot"</button> })}
                                    {(c.state != "closed").then(|| view! { <button class="btn small" on:click=move |_| set_state("closed")>"Done"</button> })}
                                </div>
                            </div>
                            <div class="msgs">
                                {t.data.into_iter().map(|m| {
                                    let who = match m.source.as_str() { "bot" => "Bot", "staff" => "Staff", "business_app" => "From the phone", "history" => "Old chat", _ => "" };
                                    let tick = match m.status.as_str() { "queued" => "sending…", "sent" => "✓", "delivered" => "✓✓", "read" => "✓✓ read", "failed" => "not sent", _ => "" };
                                    view! {
                                        <div class="bubble" class:out=m.direction == "out">
                                            <div>{m.body.clone().unwrap_or_else(|| format!("[{}]", m.kind))}</div>
                                            {m.error.clone().map(|e| view! { <div class="note bad">{e}</div> })}
                                            <div class="meta">{format!("{who} {} {tick}", clock(m.created_at))}</div>
                                        </div>
                                    }
                                }).collect_view()}
                            </div>
                            {if window_open {
                                view! {
                                    <form class="composer" on:submit=move |ev| { ev.prevent_default(); send(); }>
                                        <input class="input grow" placeholder="Type a reply" aria-label="Reply" prop:value=move || text.get() on:input=move |ev| text.set(event_target_value(&ev))/>
                                        <button class="btn wa" type="submit"><Icon name="send"/>"Send"</button>
                                    </form>
                                }.into_any()
                            } else {
                                view! { <p class="note warn">"More than 24 hours since the patient's last message. WhatsApp allows a reply only after they write again."</p> }.into_any()
                            }}
                        }.into_any()
                    }
                }}
                <ErrorNote error=error/>
            </section>
        </div>
    }
}
