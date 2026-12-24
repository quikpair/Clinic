//! Pay first (mock-up docs/mockups/pay-first.html, port step 14b): the rules in Settings, and letting a patient go
//! ahead where a step was refused.

use super::settings::{loading, opts, save, select};
use super::stock::get;
use crate::app::Ctx;
use clinicflow_domain::pay_first::NOT_PAID;
use clinicflow_ui_kit::ErrorNote;
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Stage {
    key: String,
    label: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Rules {
    rules: Value,
    stages: Vec<Stage>,
    clinics: Vec<super::reports::Clinic>,
    can_change: bool,
}

#[component]
pub fn PayFirstPart() -> impl IntoView {
    let data = RwSignal::new(None::<Rules>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let saved = RwSignal::new(false);
    let pick = RwSignal::new(json!({"clinic": ""}));
    let clinic = Memo::new(move |_| pick.with(|p| p["clinic"].as_str().unwrap_or_default().to_owned()));
    let form = RwSignal::new(json!({}));
    Effect::new(move |_| {
        saved.set(false);
        get(format!("/admin/pay-first?clinic_id={}", clinic.get()), data, error);
    });
    Effect::new(move |_| {
        if let Some(d) = data.get() {
            form.set(d.rules);
        }
    });
    let keep = move |_| {
        saved.set(false);
        save(format!("/admin/pay-first?clinic_id={}", clinic.get_untracked()), form.get_untracked(), busy, error, move |_| saved.set(true));
    };
    view! {
        <ErrorNote error=error/>
        <div class="panel"><div class="section">
            <span class="section-title">"Pay first"</span>
            <p class="muted">"Which bills must be paid before the next step. Someone allowed to can still let a patient go ahead, with a reason."</p>
            {move || match data.get() {
                None => loading(),
                Some(d) => {
                    let whole = clinic.get_untracked().is_empty();
                    let mut places = vec![(String::new(), "All clinics".to_string())];
                    places.extend(d.clinics.iter().map(|c| (c.id.clone(), c.name.clone())));
                    let choices = if whole { opts(&[("", "Pay later"), ("yes", "Pay first")]) } else { opts(&[("", "As for all clinics"), ("yes", "Pay first"), ("no", "Pay later")]) };
                    view! {
                        {(d.clinics.len() > 1).then(|| select("For", pick, "clinic", places))}
                        {d.stages.into_iter().filter_map(|s| {
                            let known = clinicflow_domain::pay_first::STAGES.iter().find(|(k, _)| *k == s.key)?;
                            Some(select(known.1, form, known.0, choices.clone()))
                        }).collect_view()}
                        <div class="row-end">
                            <Show when=move || saved.get()><span class="note-ok" role="status">"Saved"</span></Show>
                            {if d.can_change {
                                view! { <button class="btn primary" disabled=move || busy.get() on:click=keep>"Save"</button> }.into_any()
                            } else {
                                view! { <p class="muted">"Only a company admin can change this for all clinics."</p> }.into_any()
                            }}
                        </div>
                    }.into_any()
                }
            }}
        </div></div>
    }
}

pub(crate) fn may_go_ahead() -> bool {
    expect_context::<Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.user.permissions.iter().any(|p| p == "payments.override_pay_first")))
}

/// Under a refusal because of an unpaid bill, for those allowed to: why, and go ahead. `done` tries the step again.
#[component]
pub(crate) fn GoAhead(#[prop(into)] shown: Signal<bool>, stage: Signal<&'static str>, #[prop(into)] id: String, done: Callback<()>) -> impl IntoView {
    let allowed = may_go_ahead();
    let id = StoredValue::new(id);
    let reason = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let go = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let body = json!({"stage": stage.get_untracked(), "id": id.get_value(), "reason": reason.get_untracked()});
        save("/pay-first/allow".into(), body, busy, error, move |_| done.run(()));
    };
    view! {
        <Show when=move || allowed && shown.get()>
            <form class="section row wrap" on:submit=go>
                <input class="input grow" aria-label="Why may they go ahead?" placeholder="Why may they go ahead?" prop:value=move || reason.get() on:input=move |ev| reason.set(event_target_value(&ev))/>
                <button class="btn" disabled=move || busy.get() || reason.with(|r| r.trim().is_empty())>"Go ahead without payment"</button>
            </form>
            <ErrorNote error=error/>
        </Show>
    }
}

/// The step was refused because the bill is not paid.
pub(crate) fn refused(error: RwSignal<Option<String>>) -> Signal<bool> {
    Signal::derive(move || error.with(|e| e.as_deref().is_some_and(|e| e.contains(NOT_PAID))))
}
