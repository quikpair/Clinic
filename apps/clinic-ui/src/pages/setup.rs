//! First run of the desktop app (D-10): this computer has no clinic yet. Create the company, its first clinic and
//! the owner login in this computer's own database, then sign the owner in.

use crate::api;
use crate::app::Ctx;
use crate::model::Session;
use clinicflow_ui_kit::{ErrorNote, Logo};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};

#[component]
pub fn Setup() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let f = || RwSignal::new(String::new());
    let (name, slug, code, clinic_name, clinic_code) = (f(), f(), f(), f(), f());
    let (owner_name, owner_email, owner_password) = (f(), f(), f());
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
                </div>
            </div>
            <div class="signin-form">
                <form on:submit=submit>
                    <h1>"Set up this clinic"</h1>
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
            </div>
        </div>
    }
}
