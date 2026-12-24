//! Live updates: one question waits at the server until something changes, then the screens that show it load again.
//! Every screen still asks by itself now and then, in case the connection was lost.

use crate::api;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use std::time::Duration;

#[derive(Clone, Debug, Default, Deserialize)]
struct Changed {
    now: i64,
    #[serde(default)]
    tables: Vec<String>,
}

/// What changed last; in context below [`listen`].
#[derive(Clone, Copy)]
struct Heard(RwSignal<Changed>);

fn sleep(ms: u64) -> impl Future<Output = ()> {
    let wait = js_sys::Promise::new(&mut |done, _| {
        if let Some(w) = web_sys::window() {
            let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(&done, ms as i32);
        }
    });
    async move {
        let _ = wasm_bindgen_futures::JsFuture::from(wait).await;
    }
}

/// Keep asking for changes while this part of the page is open. `device`: a paired TV instead of a signed-in person.
pub fn listen(device: bool) {
    let heard = RwSignal::new(Changed::default());
    provide_context(Heard(heard));
    spawn_local(async move {
        let mut since = None::<i64>;
        loop {
            let at = since.map(|s| format!("?since={s}")).unwrap_or_default();
            let r = if device { api::device_get::<Changed>(&format!("/device/live{at}")).await } else { api::get::<Changed>(&format!("/live{at}")).await };
            // The page was left: stop.
            if heard.try_get_untracked().is_none() {
                return;
            }
            match r {
                Ok(c) => {
                    since = Some(c.now);
                    if !c.tables.is_empty() {
                        heard.set(c);
                    }
                    // Changes come in bursts: gather them.
                    sleep(700).await;
                }
                Err(e) if e == api::SIGNED_OUT || e == api::UNPAIRED => return,
                Err(_) => sleep(8000).await,
            }
        }
    });
}

/// Load again when one of `tables` changes, and every `seconds` whatever happens.
pub fn refresh(tables: &'static [&'static str], seconds: u64, load: impl Fn() + Copy + 'static) {
    if let Some(Heard(heard)) = use_context::<Heard>() {
        Effect::new(move |before: Option<()>| {
            let ours = heard.with(|c| c.tables.iter().any(|t| t == "*" || tables.contains(&t.as_str())));
            if before.is_some() && ours {
                load();
            }
        });
    }
    let tick = set_interval_with_handle(load, Duration::from_secs(seconds)).ok();
    on_cleanup(move || {
        if let Some(t) = tick {
            t.clear();
        }
    });
}
