//! Meta Embedded Signup, the same flow as today's ClinicFlow: load Facebook's SDK when the page opens, open the
//! popup from the click, collect the code (FB.login) and the business account (the `WA_EMBEDDED_SIGNUP` window
//! message). With coexistence Meta finishes with `FINISH_WHATSAPP_BUSINESS_APP_ONBOARDING` and sends only
//! `waba_id`; the server finds the number. The code is exchanged on the server, never here.

use js_sys::{Function, Promise, Reflect};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

#[derive(Debug, Clone, Default)]
pub struct SignupResult {
    pub code: String,
    pub waba_id: String,
    pub phone_number_id: Option<String>,
    pub business_id: Option<String>,
    pub coexistence: bool,
}

fn fb() -> Option<JsValue> {
    let w = web_sys::window()?;
    Reflect::get(&w, &"FB".into()).ok().filter(|v| !v.is_undefined() && !v.is_null())
}

fn js(v: &Value) -> JsValue {
    js_sys::JSON::parse(&v.to_string()).unwrap_or(JsValue::NULL)
}

/// Load the SDK ahead of the click, so the popup opens straight away and the browser does not block it.
pub async fn load_sdk(app_id: &str, version: &str) -> Result<(), String> {
    if fb().is_some() {
        return Ok(());
    }
    let window = web_sys::window().ok_or("no window")?;
    let doc = window.document().ok_or("no document")?;
    let init = json!({"appId": app_id, "autoLogAppEvents": true, "xfbml": false, "version": version});
    let promise = Promise::new(&mut |resolve: Function, reject: Function| {
        let init = init.clone();
        let on_ready = Closure::once_into_js(move || {
            if let Some(fb) = fb()
                && let Ok(f) = Reflect::get(&fb, &"init".into())
            {
                let _ = f.unchecked_ref::<Function>().call1(&fb, &js(&init));
            }
            let _ = resolve.call0(&JsValue::NULL);
        });
        let _ = Reflect::set(&window, &"fbAsyncInit".into(), &on_ready);
        if let Ok(el) = doc.create_element("script") {
            let s: web_sys::HtmlScriptElement = el.unchecked_into();
            s.set_src("https://connect.facebook.net/en_US/sdk.js");
            s.set_async(true);
            s.set_cross_origin(Some("anonymous"));
            let on_err = Closure::once_into_js(move || {
                let _ = reject.call1(&JsValue::NULL, &"Facebook could not load. Check the internet and try again.".into());
            });
            s.set_onerror(Some(on_err.unchecked_ref()));
            if let Some(head) = doc.head() {
                let _ = head.append_child(&s);
            }
        }
    });
    JsFuture::from(promise).await.map(|_| ()).map_err(|e| e.as_string().unwrap_or_else(|| "Facebook could not load".into()))
}

/// Open the popup. `Ok(None)` when the clinic closed it before the end.
pub async fn embedded_signup(app_id: &str, config_id: &str, version: &str, coexistence: bool) -> Result<Option<SignupResult>, String> {
    load_sdk(app_id, version).await?;
    let fb = fb().ok_or("Facebook did not load")?;
    let window = web_sys::window().ok_or("no window")?;

    let session: Rc<RefCell<(Option<SignupResult>, Option<String>)>> = Rc::default();
    let s2 = session.clone();
    let on_message = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |ev: web_sys::MessageEvent| {
        if !ev.origin().ends_with("facebook.com") {
            return;
        }
        let Some(text) = ev.data().as_string() else { return };
        let Ok(v) = serde_json::from_str::<Value>(&text) else { return };
        if v["type"] != "WA_EMBEDDED_SIGNUP" {
            return;
        }
        let event = v["event"].as_str().unwrap_or_default();
        let d = &v["data"];
        let mut st = s2.borrow_mut();
        if event == "ERROR" {
            st.1 = Some(d["error_message"].as_str().unwrap_or("Meta reported an error during signup.").to_owned());
        } else if event.starts_with("FINISH") {
            let s = |k: &str| d[k].as_str().filter(|x| !x.is_empty()).map(str::to_owned);
            st.0 = Some(SignupResult {
                code: String::new(),
                waba_id: s("waba_id").unwrap_or_default(),
                phone_number_id: s("phone_number_id"),
                business_id: s("business_id"),
                coexistence: event == "FINISH_WHATSAPP_BUSINESS_APP_ONBOARDING",
            });
        }
    });
    window.add_event_listener_with_callback("message", on_message.as_ref().unchecked_ref()).map_err(|_| "cannot listen for Meta")?;

    let extras = if coexistence {
        json!({"setup": {}, "featureType": "whatsapp_business_app_onboarding", "sessionInfoVersion": "3"})
    } else {
        json!({"setup": {}, "sessionInfoVersion": "3"})
    };
    let opts = json!({"config_id": config_id, "response_type": "code", "override_default_response_type": true, "extras": extras});
    let login: Function = Reflect::get(&fb, &"login".into()).map_err(|_| "Facebook did not load")?.unchecked_into();
    let promise = Promise::new(&mut |resolve: Function, _reject: Function| {
        let cb = Closure::once_into_js(move |response: JsValue| {
            let code = Reflect::get(&response, &"authResponse".into())
                .ok()
                .filter(|a| a.is_object())
                .and_then(|a| Reflect::get(&a, &"code".into()).ok())
                .unwrap_or(JsValue::NULL);
            let _ = resolve.call1(&JsValue::NULL, &code);
        });
        let _ = login.call2(&fb, &cb, &js(&opts));
    });
    let code = JsFuture::from(promise).await.ok().and_then(|c| c.as_string());
    let _ = window.remove_event_listener_with_callback("message", on_message.as_ref().unchecked_ref());
    drop(on_message);

    let (found, failure) = session.borrow().clone();
    if let Some(f) = failure {
        return Err(f);
    }
    match (code, found) {
        (Some(code), Some(mut r)) if !r.waba_id.is_empty() => {
            r.code = code;
            Ok(Some(r))
        }
        _ => Ok(None),
    }
}
