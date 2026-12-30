//! First run of the desktop app (D-10): this computer has no clinic yet. Either create the company, its first clinic
//! and the owner login in this computer's own database, or connect to a company that already works in ClinicFlow
//! online (its data is copied here and kept in step, doc 03). Then sign in.

use crate::api;
use crate::app::Ctx;
use crate::model::Session;
use clinicflow_ui_kit::{Chips, ErrorNote, Logo};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};

#[component]
pub fn Setup() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let f = || RwSignal::new(String::new());
    let (name, slug, code, clinic_name, clinic_code) = (f(), f(), f(), f(), f());
    let (owner_name, owner_email, owner_password) = (f(), f(), f());
    let (cloud, account, admin_email, admin_password, app_code, pc_name) = (f(), f(), f(), f(), f(), f());
    let mode = RwSignal::new("new".to_owned());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);

    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get() {
            return;
        }
        busy.set(true);
        error.set(None);
        let account = slug.get_untracked().trim().to_lowercase();
        let (email, password) = (owner_email.get_untracked().trim().to_owned(), owner_password.get_untracked());
        let body = json!({
            "slug": account,
            "company": {
                "name": name.get_untracked(), "code": code.get_untracked().trim().to_uppercase(),
                "clinic_name": clinic_name.get_untracked(), "clinic_code": clinic_code.get_untracked().trim().to_uppercase(),
                "owner_name": owner_name.get_untracked(), "owner_email": email, "owner_password": password,
            },
        });
        spawn_local(async move {
            let done = async {
                api::post::<Value>("/setup", body).await?;
                api::post::<Session>("/auth/login", json!({"clinic": account, "email": email, "password": password})).await
            };
            match done.await {
                Ok(s) => {
                    api::set_token(Some(s.token.clone()));
                    ctx.session.set(Some(s));
                }
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };

    let connect = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get() {
            return;
        }
        busy.set(true);
        error.set(None);
        let (email, password) = (admin_email.get_untracked().trim().to_owned(), admin_password.get_untracked());
        let body = json!({
            "cloud": cloud.get_untracked(), "clinic": account.get_untracked().trim().to_lowercase(),
            "email": email, "password": password, "code": app_code.get_untracked(), "name": pc_name.get_untracked(),
        });
        spawn_local(async move {
            let done = async {
                let r = api::post::<Value>("/setup/connect", body).await?;
                let slug = r["clinic"].as_str().unwrap_or_default().to_owned();
                api::post::<Session>("/auth/login", json!({"clinic": slug, "email": email, "password": password})).await
            };
            match done.await {
                Ok(s) => {
                    api::set_token(Some(s.token.clone()));
                    ctx.session.set(Some(s));
                }
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };

    let input = move |id: &'static str, label: &'static str, sig: RwSignal<String>, ty: &'static str, hint: &'static str| {
        view! {
            <div class="field">
                <label for=id>{label}</label>
                <input id=id class="input" type=ty required autocomplete="off" prop:value=move || sig.get() on:input=move |ev| sig.set(event_target_value(&ev))/>
                {(!hint.is_empty()).then(|| view! { <span class="hint">{hint}</span> })}
            </div>
        }
    };

    view! {
        <div class="signin">
            <div class="signin-art">
                <div class="brand"><Logo/>"ClinicFlow"</div>
                <div>
                    <h2>"Set up this clinic"</h2>
                    <p>"Everything is kept on this computer and works without internet. Other computers and tablets in the clinic can use it over the clinic network."</p>
                    <p>"Already on ClinicFlow online? Connect this PC and it keeps both in step."</p>
                </div>
            </div>
            <div class="signin-form">
                <h1>{move || match mode.get().as_str() { "new" => "Set up this clinic", "restore" => "Restore a backup", _ => "Connect to ClinicFlow online" }}</h1>
                <div class="seg setup-way">
                    <Chips options=vec![("new".into(), "New clinic".into()), ("connect".into(), "Connect online".into()), ("restore".into(), "Restore backup".into())] selected=mode label="How to set up"/>
                </div>
                {move || if mode.get() == "restore" {
                    view! { <Restore/> }.into_any()
                } else if mode.get() == "new" {
                    view! {
                <form on:submit=submit>
                            {input("su-name", "Clinic or company name", name, "text", "")}
                            {input("su-slug", "Account name", slug, "text", "Staff type this to sign in, e.g. alshifa")}
                            {input("su-code", "Company code", code, "text", "2–6 capitals, used in patient numbers (ASC)")}
                            {input("su-clinic", "First clinic", clinic_name, "text", "")}
                            {input("su-ccode", "Clinic code", clinic_code, "text", "2–6 capitals, used in bill numbers (PMN)")}
                            {input("su-oname", "Your name", owner_name, "text", "")}
                            {input("su-oemail", "Your email", owner_email, "email", "")}
                            {input("su-opass", "Password", owner_password, "password", "At least 8 characters")}
                            <ErrorNote error=error/>
                            <button class="btn primary wide" type="submit" disabled=move || busy.get()>
                                {move || if busy.get() { "Setting up…" } else { "Set up and sign in" }}
                            </button>
                        </form>
                    }.into_any()
                } else {
                    view! {
                        <form on:submit=connect>
                            <p class="muted">"For a clinic that already uses ClinicFlow online. Its data is copied to this PC, works without internet, and syncs by itself."</p>
                            {input("cn-cloud", "ClinicFlow online address", cloud, "text", "e.g. clinic-portal.quikpair.com")}
                            {input("cn-account", "Account name", account, "text", "The name staff type to sign in online")}
                            {input("cn-email", "Clinic admin email", admin_email, "email", "")}
                            {input("cn-pass", "Password", admin_password, "password", "")}
                            <div class="field">
                                <label for="cn-code">"Code from your app"</label>
                                <input id="cn-code" class="input" type="text" inputmode="numeric" autocomplete="one-time-code" prop:value=move || app_code.get() on:input=move |ev| app_code.set(event_target_value(&ev))/>
                                <span class="hint">"Only if two-step sign-in is on for you"</span>
                            </div>
                            <div class="field">
                                <label for="cn-name">"Name for this PC"</label>
                                <input id="cn-name" class="input" type="text" autocomplete="off" placeholder="Front desk" prop:value=move || pc_name.get() on:input=move |ev| pc_name.set(event_target_value(&ev))/>
                                <span class="hint">"Shown in ClinicFlow online's list of PCs"</span>
                            </div>
                            <ErrorNote error=error/>
                            <button class="btn primary wide" type="submit" disabled=move || busy.get()>
                                {move || if busy.get() { "Connecting and copying…" } else { "Connect and copy" }}
                            </button>
                            <p class="hint">"Copying can take a minute."</p>
                        </form>
                    }.into_any()
                }}
            </div>
        </div>
    }
}

/// A clinic that was kept on another PC, from its backup file. Staff sign in as before.
#[component]
fn Restore() -> impl IntoView {
    let file = NodeRef::<leptos::html::Input>::new();
    let password = RwSignal::new(String::new());
    let (busy, error, done) = (RwSignal::new(false), RwSignal::new(None::<String>), RwSignal::new(None::<(String, String)>));
    let go = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(f) = file.get_untracked().and_then(|i| i.files()).and_then(|l| l.get(0)) else {
            error.set(Some("Choose the backup file".into()));
            return;
        };
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let hidden: String = password.get_untracked().bytes().map(|b| format!("{b:02x}")).collect();
            match api::upload_with::<Value>("/setup/restore", &f, Some(("X-Backup-Password", &hidden))).await {
                Ok(v) => done.set(Some((v["name"].as_str().unwrap_or_default().into(), v["clinic"].as_str().unwrap_or_default().into()))),
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };
    move || {
        match done.get() {
        Some((name, account)) => view! {
            <p class="note ok" role="status">{format!("{name} is back on this PC.")}</p>
            <p>"Sign in as before. Clinic account: "<strong>{account}</strong></p>
            <button class="btn primary wide" on:click=move |_| { let _ = web_sys::window().map(|w| w.location().reload()); }>"Go to sign in"</button>
        }.into_any(),
        None => view! {
            <form on:submit=go>
                <p class="muted">"For a clinic that was kept on a PC, not online. A clinic from ClinicFlow online does not need this: connect to it."</p>
                <div class="field">
                    <label for="rs-file">"Backup file"</label>
                    <input id="rs-file" class="input" type="file" accept=".cfbackup" required node_ref=file/>
                </div>
                <div class="field">
                    <label for="rs-pass">"Backup password"</label>
                    <input id="rs-pass" class="input" type="password" required autocomplete="off" prop:value=move || password.get() on:input=move |ev| password.set(event_target_value(&ev))/>
                </div>
                <ErrorNote error=error/>
                <button class="btn primary wide" type="submit" disabled=move || busy.get()>{move || if busy.get() { "Bringing it back…" } else { "Restore" }}</button>
                <p class="hint">"This can take some minutes."</p>
            </form>
        }.into_any(),
    }
    }
}
