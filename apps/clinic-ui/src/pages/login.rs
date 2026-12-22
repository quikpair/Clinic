use crate::api;
use crate::app::Ctx;
use crate::model::Session;
use clinicflow_ui_kit::ErrorNote;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;

#[component]
pub fn Login() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let clinic = RwSignal::new(String::new());
    let email = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let server = RwSignal::new(api::base());
    let more = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);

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
            match api::post::<Session>("/auth/login", body).await {
                Ok(s) => {
                    api::set_token(Some(s.token.clone()));
                    ctx.session.set(Some(s));
                }
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };

    view! {
        <div class="signin">
            <div class="signin-art">
                <div class="brand"><span class="mark" aria-hidden="true">"CF"</span>"ClinicFlow"</div>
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
                <form on:submit=submit>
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
                            <span class="hint">"The clinic hub on your network, or leave empty for ClinicFlow cloud."</span>
                        </div>
                    </Show>
                    <ErrorNote error=error/>
                    <button class="btn primary wide" type="submit" disabled=move || busy.get()>
                        {move || if busy.get() { "Signing in…" } else { "Sign in" }}
                    </button>
                    <button class="btn ghost small" type="button" on:click=move |_| more.update(|m| *m = !*m)>
                        {move || if more.get() { "Hide server" } else { "Change server" }}
                    </button>
                </form>
            </div>
        </div>
    }
}
