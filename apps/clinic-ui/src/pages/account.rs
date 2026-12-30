//! My account (mock-up docs/mockups/my-account.html, port step 1b): password, two-step sign-in, devices; and the page a
//! "forgot password" link opens.

use super::settings::{loading, save, text_with};
use super::stock::get;
use crate::util::ago_text;
use clinicflow_ui_kit::{Badge, ErrorNote, Logo};
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Device {
    id: String,
    name: String,
    last_seen_at: i64,
    this: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Mine {
    name: String,
    email: String,
    two_step: bool,
    devices: Vec<Device>,
}

fn open() -> Signal<bool> {
    Signal::derive(|| false)
}

#[component]
pub fn Account() -> impl IntoView {
    let data = RwSignal::new(None::<Mine>);
    let error = RwSignal::new(None::<String>);
    let load = move || get("/me/account".into(), data, error);
    load();
    view! {
        <div class="page">
        <ErrorNote error=error/>
        {move || match data.get() {
            None => loading(),
            Some(d) => {
                let others = d.devices.len() > 1;
                view! {
                    <p class="muted">{format!("{}, {}", d.name, d.email)}</p>
                    <div class="two-up">
                    <PasswordPart/>
                    <TwoStep at="/me/two-step" on=d.two_step changed=Callback::new(move |_| load())/>
                    <super::my_notifications::MyNotifications/>
                    <div class="panel"><div class="section">
                        <span class="section-title">"Where you are signed in"</span>
                        {d.devices.into_iter().map(|x| view! { <DeviceRow d=x changed=Callback::new(move |_| load())/> }).collect_view()}
                        {others.then(|| view! { <SignOut id=None label="Sign out everywhere else" changed=Callback::new(move |_| load())/> })}
                    </div></div>
                    // Administrators have it in Settings.
                    {expect_context::<crate::app::Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| {
                        s.has("ai_connectors") && !s.is_admin() && s.user.permissions.iter().any(|p| p == "ai.connect")
                    })).then(|| view! { <super::assistants::AssistantsPart/> })}
                    </div>
                }.into_any()
            }
        }}
        </div>
    }
}

#[component]
fn DeviceRow(d: Device, changed: Callback<()>) -> impl IntoView {
    view! {
        <div class="spread">
            <div><strong>{d.name.clone()}</strong><div class="muted small">{if d.this { "This device".to_owned() } else { format!("Used {}", ago_text(d.last_seen_at)) }}</div></div>
            {(!d.this).then(|| view! { <SignOut id=Some(d.id.clone()) label="Sign out" changed=changed/> })}
        </div>
    }
}

#[component]
fn SignOut(id: Option<String>, label: &'static str, changed: Callback<()>) -> impl IntoView {
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let go = move |_| save("/me/devices/sign-out".into(), json!({"id": id}), busy, error, move |_| changed.run(()));
    view! { <div><button class="btn small" disabled=move || busy.get() on:click=go>{label}</button><ErrorNote error=error/></div> }
}

#[component]
fn PasswordPart() -> impl IntoView {
    let form = RwSignal::new(json!({"old": "", "new": ""}));
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let said = RwSignal::new(false);
    let go = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        said.set(false);
        save("/me/password".into(), form.get_untracked(), busy, error, move |_| {
            form.set(json!({"old": "", "new": ""}));
            said.set(true);
        });
    };
    view! {
        <div class="panel"><form class="section" on:submit=go>
            <span class="section-title">"Password"</span>
            {text_with("Password now", form, "old", "password", "", open())}
            {text_with("New password", form, "new", "password", "At least 8 characters. You are signed out on your other devices.", open())}
            <ErrorNote error=error/>
            {move || said.get().then(|| view! { <p class="note ok" role="status">"Password changed"</p> })}
            <div class="row-end"><button class="btn primary" disabled=move || busy.get()>"Change password"</button></div>
        </form></div>
    }
}

/// Also used by super admin: `at` is where its three calls are.
#[component]
pub fn TwoStep(at: &'static str, on: bool, changed: Callback<()>) -> impl IntoView {
    let form = RwSignal::new(json!({"password": "", "code": ""}));
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    // (key, QR) while it is being set up, then the codes for a lost phone.
    let setup = RwSignal::new(None::<(String, String)>);
    let codes = RwSignal::new(Vec::<String>::new());
    let first = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        save(format!("{at}/{}", if on { "off" } else { "start" }), form.get_untracked(), busy, error, move |v: Value| {
            form.set(json!({"password": "", "code": ""}));
            if on {
                changed.run(());
            } else {
                let t = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
                setup.set(Some((t("key"), t("qr"))));
            }
        });
    };
    let confirm = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        save(format!("{at}/confirm"), form.get_untracked(), busy, error, move |v: Value| {
            codes.set(v["codes"].as_array().map(|a| a.iter().filter_map(|c| c.as_str().map(str::to_owned)).collect()).unwrap_or_default());
        });
    };
    view! {
        <div class="panel"><div class="section">
            <div class="spread"><span class="section-title">"Two-step sign-in"</span>
                {move || if on || !codes.get().is_empty() { view! { <Badge tone="ok">"On"</Badge> }.into_any() } else { view! { <Badge tone="">"Off"</Badge> }.into_any() }}</div>
            <p class="muted">"After your password you enter a code from an app on your phone, such as Google Authenticator. Someone who learns your password still cannot get in."</p>
            {move || {
                let ready = codes.get();
                if !ready.is_empty() {
                    view! {
                        <p class="note-ok">"It is on. Keep these codes on paper: each one lets you in once if you lose your phone. They are not shown again."</p>
                        <ul class="codes mono">{ready.into_iter().map(|c| view! { <li>{c}</li> }).collect_view()}</ul>
                        <div class="row-end"><button class="btn primary" on:click=move |_| changed.run(())>"I have kept them"</button></div>
                    }.into_any()
                } else if let Some((key, qr)) = setup.get() {
                    view! {
                        <form class="form-grid" on:submit=confirm>
                            <p>"Scan this with the app on your phone, then enter the code it shows."</p>
                            <div class="two-qr" role="img" aria-label="QR for the authenticator app" inner_html=qr></div>
                            <p class="muted small">"Cannot scan? Type this key in the app: "<span class="mono wrap">{key}</span></p>
                            {text_with("Code", form, "code", "text", "", open())}
                            <div class="row-end"><button class="btn primary" disabled=move || busy.get()>"Turn on"</button></div>
                        </form>
                    }.into_any()
                } else {
                    view! {
                        <form class="form-grid" on:submit=first>
                            {text_with("Your password", form, "password", "password", "", open())}
                            <div class="row-end"><button class="btn" disabled=move || busy.get()>{if on { "Turn off" } else { "Set up" }}</button></div>
                        </form>
                    }.into_any()
                }
            }}
            <ErrorNote error=error/>
        </div></div>
    }
}

/// `/reset#<company>.<code>`
#[component]
pub fn ResetPage() -> impl IntoView {
    let location = web_sys::window().map(|w| w.location());
    let code = location.as_ref().and_then(|l| l.hash().ok()).unwrap_or_default().trim_start_matches('#').to_owned();
    // The code leaves the address bar and the browser's history at once.
    if let Some(h) = web_sys::window().and_then(|w| w.history().ok()) {
        let _ = h.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/reset"));
    }
    let form = RwSignal::new(json!({"code": code, "password": ""}));
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let done = RwSignal::new(None::<String>);
    let go = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        save("/auth/reset".into(), form.get_untracked(), busy, error, move |v: Value| done.set(v["clinic"].as_str().map(str::to_owned)));
    };
    view! {
        <style>{clinicflow_ui_kit::CSS}</style>
        <div class="app"><div class="signin">
            <div class="signin-art"><div class="brand"><Logo/>"ClinicFlow"</div></div>
            <div class="signin-form">
                {move || match done.get() {
                    Some(clinic) => view! {
                        <div>
                            <h1>"Password changed"</h1>
                            <p>{format!("Sign in to {clinic} with your new password.")}</p>
                            <a class="btn primary wide" href="/">"Sign in"</a>
                        </div>
                    }.into_any(),
                    None => view! {
                        <form on:submit=go>
                            <h1>"Set a new password"</h1>
                            {text_with("New password", form, "password", "password", "At least 8 characters", open())}
                            <ErrorNote error=error/>
                            <button class="btn primary wide" type="submit" disabled=move || busy.get()>"Save"</button>
                        </form>
                    }.into_any(),
                }}
            </div>
        </div></div>
    }
}
