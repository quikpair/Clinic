use crate::api;
use crate::app::Ctx;
use crate::model::Session;
use clinicflow_ui_kit::{ErrorNote, Logo};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::json;

/// Sign in; on a desktop app that has no clinic yet, "Set up this clinic" instead. The desktop app starts its own
/// database first (a few seconds the very first time), so wait for the server before choosing.
#[component]
pub fn Login() -> impl IntoView {
    // None: still waiting for the server.
    // The phone app has no server to wait for, and must offer "Change server" when the saved one is not there.
    let setup = RwSignal::new(api::in_phone_app().then_some(false));
    spawn_local(async move {
        if setup.get_untracked().is_some() {
            return;
        }
        for attempt in 0..180 {
            match api::get::<serde_json::Value>("/setup").await {
                Ok(v) => {
                    setup.set(Some(v["needed"].as_bool().unwrap_or(false)));
                    return;
                }
                // A cloud or hub server that answers with an error still means "sign in".
                Err(e) if !e.starts_with("Cannot reach") || attempt == 179 => {
                    setup.set(Some(false));
                    return;
                }
                Err(_) => crate::util::sleep_ms(1000).await,
            }
        }
    });
    move || match setup.get() {
        None => view! { <div class="signin"><div class="signin-form"><p class="muted" role="status">"Starting ClinicFlow…"</p></div></div> }.into_any(),
        Some(true) => view! { <super::setup::Setup/> }.into_any(),
        Some(false) => view! { <SignIn/> }.into_any(),
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Answer {
    Code { two_step: String },
    In(Box<Session>),
}

#[component]
fn SignIn() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let clinic = RwSignal::new(String::new());
    let email = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let server = RwSignal::new(api::base());
    let more = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let ticket = RwSignal::new(None::<String>);
    let code = RwSignal::new(String::new());
    let note = RwSignal::new(None::<&'static str>);

    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get() {
            return;
        }
        if more.get() {
            api::save_server(&server.get());
        }
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let body = json!({"clinic": clinic.get_untracked(), "email": email.get_untracked(), "password": password.get_untracked()});
            match api::post::<Answer>("/auth/login", body).await {
                Ok(Answer::In(s)) => {
                    api::set_token(Some(s.token.clone()));
                    ctx.session.set(Some(*s));
                }
                Ok(Answer::Code { two_step }) => ticket.set(Some(two_step)),
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };
    let submit_code = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get() {
            return;
        }
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::post::<Session>("/auth/login/code", json!({"ticket": ticket.get_untracked(), "code": code.get_untracked()})).await {
                Ok(s) => {
                    api::set_token(Some(s.token.clone()));
                    ctx.session.set(Some(s));
                }
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };
    let forgot = move |_| {
        note.set(None);
        if clinic.get_untracked().trim().is_empty() || email.get_untracked().trim().is_empty() {
            error.set(Some("Enter your clinic account and email first".into()));
            return;
        }
        if more.get_untracked() {
            api::save_server(&server.get_untracked());
        }
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::post::<serde_json::Value>("/auth/forgot", json!({"clinic": clinic.get_untracked(), "email": email.get_untracked()})).await {
                Ok(_) => note.set(Some("If this email signs in here, a link to set a new password is on its way. It works for an hour.")),
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };

    view! {
        <div class="signin">
            <div class="signin-art">
                <div class="brand"><Logo/>"ClinicFlow"</div>
                <div>
                    <h2>"The whole clinic day at one desk."</h2>
                    <p>"Check in, call next, bill and pay. Everyone sees the same queue."</p>
                </div>
                <div class="slips" aria-hidden="true">
                    <div class="slip"><span class="token big">"A-12"</span><strong>"With doctor"</strong><span>"Room 2"</span></div>
                    <div class="slip"><span class="token">"A-13"</span><strong>"Waiting"</strong><span>"next"</span></div>
                    <div class="slip"><span class="token">"A-14"</span><strong>"Waiting"</strong><span>"8 min"</span></div>
                </div>
            </div>
            <div class="signin-form">
                <Show when=move || ticket.get().is_some()>
                    <form on:submit=submit_code>
                        <h1>"Enter the code"</h1>
                        <div class="field">
                            <label for="code">"Code from your authenticator app"</label>
                            <input id="code" class="input" autocomplete="one-time-code" inputmode="numeric" autofocus required prop:value=move || code.get() on:input=move |ev| code.set(event_target_value(&ev))/>
                            <span class="hint">"Lost your phone? Use one of your saved codes, or ask your administrator."</span>
                        </div>
                        <ErrorNote error=error/>
                        <button class="btn primary wide" type="submit" disabled=move || busy.get()>"Sign in"</button>
                        <button class="btn ghost small" type="button" on:click=move |_| { error.set(None); code.set(String::new()); ticket.set(None) }>"Back"</button>
                    </form>
                </Show>
                <form on:submit=submit hidden=move || ticket.get().is_some()>
                    <h1>"Sign in"</h1>
                    <div class="field">
                        <label for="clinic">"Clinic account"</label>
                        <input id="clinic" class="input" autocomplete="organization" required prop:value=move || clinic.get() on:input=move |ev| clinic.set(event_target_value(&ev))/>
                    </div>
                    <div class="field">
                        <label for="email">"Email"</label>
                        <input id="email" class="input" type="email" autocomplete="username" required prop:value=move || email.get() on:input=move |ev| email.set(event_target_value(&ev))/>
                    </div>
                    <div class="field">
                        <label for="password">"Password"</label>
                        <input id="password" class="input" type="password" autocomplete="current-password" required prop:value=move || password.get() on:input=move |ev| password.set(event_target_value(&ev))/>
                    </div>
                    <Show when=move || more.get()>
                        <div class="field">
                            <label for="server">"Server"</label>
                            <input id="server" class="input" placeholder="http://192.168.1.20:7420" prop:value=move || server.get() on:input=move |ev| server.set(event_target_value(&ev))/>
                            <span class="hint">"A PC in the clinic, or leave empty for this device's own."</span>
                            {api::in_desktop_app().then(|| view! { <Nearby server=server/> })}
                        </div>
                    </Show>
                    <ErrorNote error=error/>
                    <button class="btn primary wide" type="submit" disabled=move || busy.get()>
                        {move || if busy.get() { "Signing in…" } else { "Sign in" }}
                    </button>
                    {move || note.get().map(|n| view! { <p class="note ok" role="status">{n}</p> })}
                    <button class="btn ghost small" type="button" disabled=move || busy.get() on:click=forgot>"Forgot password?"</button>
                    <button class="btn ghost small" type="button" on:click=move |_| more.update(|m| *m = !*m)>
                        {move || if more.get() { "Hide server" } else { "Change server" }}
                    </button>
                </form>
            </div>
        </div>
    }
}

#[derive(Clone, Deserialize)]
struct Near {
    name: String,
    address: String,
}

#[derive(Deserialize)]
struct Found {
    data: Vec<Near>,
}

/// PCs on the clinic network that let others use them.
#[component]
fn Nearby(server: RwSignal<String>) -> impl IntoView {
    let found = RwSignal::new(None::<Vec<Near>>);
    let (busy, error) = (RwSignal::new(false), RwSignal::new(None::<String>));
    let look = move |_| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::own_get::<Found>("/nearby").await {
                Ok(f) => found.set(Some(f.data)),
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };
    view! {
        <div class="toolbar"><button class="btn small" type="button" disabled=move || busy.get() on:click=look>{move || if busy.get() { "Looking…" } else { "Find in this clinic" }}</button></div>
        <ErrorNote error=error/>
        {move || found.get().map(|f| if f.is_empty() {
            view! { <p class="muted small" role="status">"None found. On the main PC open Settings, This PC, and let other devices use it. Both must be on the same Wi-Fi."</p> }.into_any()
        } else {
            view! { <div class="list">{f.into_iter().map(|n| {
                let a = n.address.clone();
                view! { <button class="li" type="button" on:click=move |_| server.set(a.clone())><span class="grow"><strong>{n.name}</strong><div class="sub">{n.address}</div></span></button> }
            }).collect_view()}</div> }.into_any()
        })}
    }
}
