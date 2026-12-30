//! `/r/<company>#<code>`: a lab report behind the link staff gave the patient. No sign-in. The code is after the `#`,
//! so it never reaches a server's address log.

use crate::api::{self, Data, q};
use crate::portal::{Opened, Report};
use clinicflow_ui_kit::{CSS, Logo};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::json;

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Shown {
    clinic: String,
    report: Opened,
}

#[component]
pub fn SharedReport() -> impl IntoView {
    let shown = RwSignal::new(None::<Shown>);
    let failed = RwSignal::new(None::<String>);
    let at = window().location();
    let slug = at.pathname().unwrap_or_default().trim_start_matches("/r/").trim_matches('/').to_owned();
    let code = at.hash().unwrap_or_default().trim_start_matches('#').to_owned();
    spawn_local(async move {
        match api::post::<Data<Shown>>(&format!("/shared-reports/{}", q(&slug)), json!({"code": code})).await {
            Ok(s) => shown.set(Some(s.data)),
            Err(e) => failed.set(Some(e)),
        }
    });
    view! {
        <style>{CSS}</style>
        <main class="public portal">
            <header class="public-head"><Logo/><h1>{move || shown.get().map(|s| s.clinic).unwrap_or_else(|| "Lab report".into())}</h1></header>
            {move || match (shown.get(), failed.get()) {
                (Some(s), _) => view! { <Report r=s.report back=None/> }.into_any(),
                (None, Some(e)) => view! { <section class="panel section"><h2>"Report not shown"</h2><p>{e}</p></section> }.into_any(),
                (None, None) => view! { <p class="muted">"Loading…"</p> }.into_any(),
            }}
        </main>
    }
}
