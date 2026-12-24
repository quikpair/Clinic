//! My account › Notifications (mock-up docs/mockups/my-notifications.html): on this device or not, and which kinds.

use super::settings::save;
use super::stock::get;
use crate::api;
use crate::portal_push::{BLOCKED, address, ask, iphone, supported};
use clinicflow_ui_kit::ErrorNote;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Kind {
    key: String,
    label: String,
    on: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Mine {
    key: String,
    this_device: bool,
    kinds: Vec<Kind>,
}

/// Who turned them on in this browser, so that signing in again brings them back, but only for that person.
const SLOT: &str = "clinicflow.push.staff";

fn store() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

fn remember(user: Option<&str>) {
    if let Some(s) = store() {
        let _ = match user {
            Some(u) => s.set_item(SLOT, u),
            None => s.remove_item(SLOT),
        };
    }
}

async fn turn_on(key: &str, hello: bool) -> Result<(), String> {
    let body = address(key, "/", hello).await?;
    api::post::<Value>("/me/push", body).await.map(|_| ())
}

/// After signing in: browsers change a device's address now and then, and each sign-in has its own.
pub async fn renew(user: String) {
    let mine = store().and_then(|s| s.get_item(SLOT).ok().flatten()).is_some_and(|u| u == user);
    if !mine || !supported() || web_sys::Notification::permission() != web_sys::NotificationPermission::Granted {
        return;
    }
    if let Ok(d) = api::get::<api::Data<Mine>>("/me/notifications").await {
        let _ = turn_on(&d.data.key, false).await;
    }
}

#[component]
pub fn MyNotifications() -> impl IntoView {
    let data = RwSignal::new(None::<Mine>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let user = expect_context::<crate::app::Ctx>().session.with_untracked(|s| s.as_ref().map(|s| s.user.id.clone()).unwrap_or_default());
    let user = StoredValue::new(user);
    let load = move || get("/me/notifications".into(), data, error);
    load();
    let on = move |_| {
        let key = data.with_untracked(|d| d.as_ref().map(|d| d.key.clone()).unwrap_or_default());
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let r = if ask().await { turn_on(&key, true).await } else { Err(BLOCKED.into()) };
            busy.set(false);
            match r {
                Ok(()) => {
                    remember(Some(&user.get_value()));
                    load();
                }
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let off = move |_| {
        busy.set(true);
        spawn_local(async move {
            let r = api::delete::<Value>("/me/push").await;
            busy.set(false);
            match r {
                Ok(_) => {
                    remember(None);
                    load();
                }
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let pick = move |key: String, want: bool| {
        data.update(|d| {
            if let Some(k) = d.as_mut().and_then(|d| d.kinds.iter_mut().find(|k| k.key == key)) {
                k.on = want;
            }
        });
        let off: Vec<String> = data.with_untracked(|d| d.iter().flat_map(|d| d.kinds.iter().filter(|k| !k.on).map(|k| k.key.clone())).collect());
        save("/me/notifications".into(), json!({"off": off}), busy, error, move |_| {});
    };
    view! {
        <div class="panel"><div class="section">
            <span class="section-title">"Notifications"</span>
            <ErrorNote error=error/>
            {move || data.get().map(|d| if d.this_device { view! {
                <div class="spread"><span>"On for this device"</span><button class="btn small" disabled=move || busy.get() on:click=off>"Turn off"</button></div>
            }.into_any() } else if supported() { view! {
                <div class="spread">
                    <div><strong>"Get notifications on this device"</strong><div class="muted small">"Even when ClinicFlow is closed. They never show a patient's name."</div></div>
                    <button class="btn small" disabled=move || busy.get() on:click=on>"Turn on"</button>
                </div>
            }.into_any() } else if iphone() { view! {
                <p class="muted small">"To get notifications on this iPhone, tap Share, then Add to Home Screen, and open ClinicFlow from there."</p>
            }.into_any() } else { view! {
                <p class="muted small">"This device shows new work in the bell while ClinicFlow is open. To hear about it when it is closed, turn notifications on in your phone's browser."</p>
            }.into_any() })}
            {move || data.get().filter(|d| !d.kinds.is_empty()).map(|d| view! {
                <div>
                    <div class="muted small">"Tell my devices about"</div>
                    {d.kinds.into_iter().map(|k| { let key = k.key.clone(); view! {
                        <label class="check"><input type="checkbox" prop:checked=k.on on:change=move |ev| pick(key.clone(), event_target_checked(&ev))/><span>{k.label}</span></label>
                    }}).collect_view()}
                    <div class="muted small">"The bell always shows everything. Urgent ones, like a critical lab result, always come."</div>
                </div>
            })}
        </div></div>
    }
}
