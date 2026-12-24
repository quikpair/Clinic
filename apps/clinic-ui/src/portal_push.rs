//! Notifications on the patient's phone (port step 9e): the browser asks, its push service gives this phone an
//! address, and the clinic's server sends there. `sw.js` shows them.

use crate::api::{self, Data};
use crate::portal::{path, slug, store};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Notification, NotificationPermission, PushSubscriptionOptionsInit, RegistrationOptions, ServiceWorkerRegistration};

fn slot() -> String {
    format!("clinicflow.push.{}", slug())
}

fn is_on() -> bool {
    supported() && Notification::permission() == NotificationPermission::Granted && store().and_then(|s| s.get_item(&slot()).ok().flatten()).is_some()
}

fn remember(on: bool) {
    if let Some(s) = store() {
        let _ = if on { s.set_item(&slot(), "1") } else { s.remove_item(&slot()) };
    }
}

pub fn forget() {
    remember(false);
}

fn has(target: &JsValue, name: &str) -> bool {
    js_sys::Reflect::has(target, &name.into()).unwrap_or(false)
}

pub fn supported() -> bool {
    let Some(w) = web_sys::window() else { return false };
    has(&w, "PushManager") && has(&w, "Notification") && has(&w.navigator(), "serviceWorker")
}

/// An iPhone gives web pages notifications only once they are on the home screen.
pub fn iphone() -> bool {
    web_sys::window().and_then(|w| w.navigator().user_agent().ok()).is_some_and(|a| a.contains("iPhone") || a.contains("iPad"))
}

/// Let the phone put this clinic's portal on the home screen.
pub fn manifest() {
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else { return };
    let (Some(head), Ok(link)) = (doc.head(), doc.create_element("link")) else { return };
    let _ = link.set_attribute("rel", "manifest");
    let _ = link.set_attribute("href", &format!("{}/api{}", api::base(), path("/manifest")));
    let _ = head.append_child(&link);
}

/// Subscribe this browser and hand its address to the clinic. `hello`: turned on just now.
async fn subscribe(hello: bool) -> Result<(), String> {
    let key = api::get::<Data<Value>>(&path("/push")).await?.data["key"].as_str().unwrap_or_default().to_owned();
    let body = address(&key, "/p/", hello).await?;
    api::post::<Value>(&path("/push"), body).await.map(|_| ())
}

/// Ask the person; false when they or the browser said no.
pub async fn ask() -> bool {
    let asked = match Notification::request_permission() {
        Ok(p) => JsFuture::from(p).await.ok().and_then(|v| v.as_string()),
        Err(_) => None,
    };
    asked.as_deref() == Some("granted")
}

pub const BLOCKED: &str = "Notifications are blocked for this page. Allow them in the browser's settings, then try again.";

/// This browser's address at its push service, for the pages under `under`.
pub async fn address(key: &str, under: &str, hello: bool) -> Result<Value, String> {
    let no = |_: JsValue| "Notifications could not be turned on in this browser.".to_string();
    let workers = web_sys::window().ok_or("No window")?.navigator().service_worker();
    let scope = RegistrationOptions::new();
    scope.set_scope(under);
    JsFuture::from(workers.register_with_options("/sw.js", &scope)).await.map_err(no)?;
    let reg: ServiceWorkerRegistration = JsFuture::from(workers.ready().map_err(no)?).await.map_err(no)?.unchecked_into();
    let options = PushSubscriptionOptionsInit::new();
    options.set_user_visible_only(true);
    options.set_application_server_key(&JsValue::from_str(key));
    let sub = JsFuture::from(reg.push_manager().map_err(no)?.subscribe_with_options(&options).map_err(no)?).await.map_err(no)?;
    let text = js_sys::JSON::stringify(&sub).map_err(no)?.as_string().unwrap_or_default();
    let sub: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok(json!({"endpoint": sub["endpoint"], "p256dh": sub["keys"]["p256dh"], "auth": sub["keys"]["auth"], "hello": hello}))
}

/// Browsers change a phone's address now and then: give the clinic today's.
pub async fn renew() {
    if is_on() {
        let _ = subscribe(false).await;
    }
}

#[component]
pub fn PushCard() -> impl IntoView {
    let on = RwSignal::new(is_on());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let turn_on = move |_| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let r = if ask().await { subscribe(true).await } else { Err(BLOCKED.into()) };
            busy.set(false);
            match r {
                Ok(()) => {
                    remember(true);
                    on.set(true);
                }
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let turn_off = move |_| {
        busy.set(true);
        spawn_local(async move {
            let r = api::delete::<Value>(&path("/push")).await;
            busy.set(false);
            match r {
                Ok(_) => {
                    remember(false);
                    on.set(false);
                }
                Err(e) => error.set(Some(e)),
            }
        });
    };
    if !supported() {
        return iphone()
            .then(|| view! { <p class="muted small">"To get notifications on this iPhone, tap Share, then Add to Home Screen, and open it from there."</p> })
            .into_any();
    }
    view! {
        <section class="panel section">
            <clinicflow_ui_kit::ErrorNote error=error/>
            {move || if on.get() { view! {
                <div class="spread"><span class="muted">"Notifications are on for this phone."</span><button class="btn small" disabled=move || busy.get() on:click=turn_off>"Turn off"</button></div>
            }.into_any() } else { view! {
                <div class="spread"><div><strong>"Get notifications on this phone"</strong><div class="sub">"Your token, bookings and when a report is ready."</div></div>
                    <button class="btn" disabled=move || busy.get() on:click=turn_on>"Turn on"</button></div>
            }.into_any() }}
        </section>
    }
    .into_any()
}
