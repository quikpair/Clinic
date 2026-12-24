//! Paying online (mock-up docs/mockups/online-payments.html, port step 9h): Settings › Online payment, and the link or
//! UPI QR for one bill.

use super::settings::{save, text, text_with, tick};
use super::stock::get;
use crate::util::ago;
use clinicflow_ui_kit::{Badge, ErrorNote, parse_rupees, rs};
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Account {
    practice: bool,
    key_id: Option<String>,
    webhook: bool,
    webhook_url: Option<String>,
}

#[component]
pub fn OnlinePart() -> impl IntoView {
    let data = RwSignal::new(None::<Account>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let form = RwSignal::new(json!({"key_id": "", "key_secret": ""}));
    let secret = RwSignal::new(None::<String>);
    let load = move || get("/online-payment".into(), data, error);
    load();
    Effect::new(move |_| {
        if let Some(d) = data.get() {
            form.set(json!({"key_id": d.key_id.unwrap_or_default(), "key_secret": ""}));
        }
    });
    let keep = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        save("/online-payment".into(), form.get_untracked(), busy, error, move |_| load());
    };
    let off = move |_| {
        secret.set(None);
        save("/online-payment/disconnect".into(), json!({}), busy, error, move |_| load());
    };
    let make = move |_| {
        save("/online-payment/webhook-secret".into(), json!({}), busy, error, move |v: Value| {
            secret.set(v["secret"].as_str().map(str::to_owned));
            load();
        })
    };
    view! {
        <ErrorNote error=error/>
        {move || data.get().filter(|d| d.practice).map(|_| view! { <p class="note-warn">"Practice mode: any key that starts with rzp_test_ works, and no money is taken."</p> })}
        <div class="panel">
            <form class="section" on:submit=keep>
                <div class="spread"><span class="section-title">"Online payment"</span>
                    {move || data.get().map(|d| match d.key_id.as_deref() {
                        None => view! { <Badge tone="">"Not connected"</Badge> }.into_any(),
                        Some(k) if k.starts_with("rzp_live_") => view! { <Badge tone="ok">"Connected"</Badge> }.into_any(),
                        Some(_) => view! { <Badge tone="warn">"Connected, test keys"</Badge> }.into_any(),
                    })}</div>
                <p class="muted">"Patients pay with your own Razorpay account, so the money goes straight to you. Staff can send a payment link or show a UPI QR from Bills, and patients can pay in the portal."</p>
                {text("Key id", form, "key_id")}
                {text_with("Key secret", form, "key_secret", "password", "From Razorpay: Account & Settings, API keys. It is kept locked and never shown again.", Signal::derive(|| false))}
                <div class="row-end">
                    {move || data.get().filter(|d| d.key_id.is_some()).map(|_| view! { <button type="button" class="btn" disabled=move || busy.get() on:click=off>"Disconnect"</button> })}
                    <button class="btn primary" disabled=move || busy.get()>"Save"</button>
                </div>
            </form>
            {move || data.get().filter(|d| d.key_id.is_some()).map(|d| view! {
                <div class="section">
                    <h3>"Hear about payments at once"</h3>
                    {match d.webhook_url {
                        None => view! { <p class="muted">"This computer cannot be reached from the internet, so it asks Razorpay every few minutes instead. Nothing to set up."</p> }.into_any(),
                        Some(url) => view! {
                            <p class="muted">"Optional. Without this, payments show within a few minutes. In Razorpay open Webhooks, add this address and secret, and tick payment_link.paid and qr_code.credited."</p>
                            <p>"Address: "<span class="mono wrap">{url}</span></p>
                            {move || secret.get().map(|s| view! { <p class="note-ok">"Secret: "<span class="mono wrap">{s}</span><br/>"Copy it now. It is not shown again."</p> })}
                            <button type="button" class="btn" disabled=move || busy.get() on:click=make>{if d.webhook { "Make a new secret" } else { "Make a secret" }}</button>
                        }.into_any(),
                    }}
                </div>
            })}
        </div>
        <FeesPart/>
    }
}

/// "1.8" → 180 hundredths of a percent.
fn percent(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() {
        return Some(0);
    }
    parse_rupees(s)
}

fn shown(v: i64) -> String {
    if v == 0 { String::new() } else { super::lists::rupees(Some(v)) }
}

/// What the bank and Razorpay keep, and who pays it online.
#[component]
fn FeesPart() -> impl IntoView {
    let data = RwSignal::new(None::<Value>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let said = RwSignal::new(false);
    let form = RwSignal::new(json!({}));
    get("/online-payment/fees".into(), data, error);
    Effect::new(move |_| {
        if let Some(d) = data.get() {
            let n = |way: &str, k: &str| shown(d[way][k].as_i64().unwrap_or(0));
            form.set(json!({
                "card_percent": n("card", "percent"), "card_fixed": n("card", "fixed"), "online_percent": n("online", "percent"),
                "online_fixed": n("online", "fixed"), "patient": d["patient_pays_online"],
            }));
        }
    });
    let keep = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        said.set(false);
        let f = form.get_untracked();
        let n = |k: &str| percent(f[k].as_str().unwrap_or_default());
        let (Some(cp), Some(cf), Some(op), Some(of)) = (n("card_percent"), n("card_fixed"), n("online_percent"), n("online_fixed")) else {
            error.set(Some("Type the fees as numbers, like 1.8".into()));
            return;
        };
        let body = json!({"card": {"percent": cp, "fixed": cf}, "online": {"percent": op, "fixed": of}, "patient_pays_online": f["patient"] == true});
        save("/online-payment/fees".into(), body, busy, error, move |_| said.set(true));
    };
    view! {
        <div class="panel"><form class="section" on:submit=keep>
            <span class="section-title">"What taking payments costs"</span>
            <p class="muted">"What your bank and Razorpay keep. Bills › Collections then shows it beside what was received."</p>
            <div class="two">
                {text("Card machine, %", form, "card_percent")}
                {text("Card machine, ₹ each", form, "card_fixed")}
                {text("Online, %", form, "online_percent")}
                {text("Online, ₹ each", form, "online_fixed")}
            </div>
            {tick("The patient pays the online fee", form, "patient")}
            <p class="hint">"It is added to payment links and shown before they pay. It is never added to a UPI QR or to cards at the counter."</p>
            <ErrorNote error=error/>
            {move || said.get().then(|| view! { <p class="note ok" role="status">"Saved"</p> })}
            <div class="row-end"><button class="btn primary" disabled=move || busy.get()>"Save"</button></div>
        </form></div>
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Request {
    id: String,
    kind: String,
    amount: i64,
    status: String,
    url: Option<String>,
    image_url: Option<String>,
    created_at: i64,
    receipt_no: Option<String>,
    excess: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Online {
    ready: bool,
    practice: bool,
    #[serde(default)]
    fee: i64,
    requests: Vec<Request>,
}

/// Under a bill that is still due.
#[component]
pub fn PayOnline(bill: String, paid: Callback<()>) -> impl IntoView {
    let bill = StoredValue::new(bill);
    let data = RwSignal::new(None::<Online>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let sent = RwSignal::new(false);
    let load = move || get(format!("/billing/bills/{}/online", bill.get_value()), data, error);
    load();
    let ask = move |kind: &'static str, send: bool| {
        sent.set(false);
        save(format!("/billing/bills/{}/online", bill.get_value()), json!({"kind": kind, "send": send}), busy, error, move |_| {
            sent.set(send);
            load();
        })
    };
    let act = move |id: String, what: &'static str| {
        save(format!("/online-payment/requests/{id}/{what}"), json!({}), busy, error, move |v: Value| if v["status"] == "paid" { paid.run(()) } else { load() })
    };
    // While a patient stands at the counter with the QR, ask often; the server never asks Razorpay more than it should.
    let quiet = RwSignal::new(false);
    crate::live::refresh(&["payment_requests"], 5, move || {
        let open = data.with_untracked(|d| d.as_ref().and_then(|d| d.requests.iter().find(|r| r.status == "created").map(|r| r.id.clone())));
        if let Some(id) = open.filter(|_| !busy.get_untracked() && !quiet.get_untracked()) {
            save(format!("/online-payment/requests/{id}/check"), json!({}), quiet, error, move |v: Value| {
                if v["status"] == "paid" {
                    paid.run(());
                } else if v["status"] != "created" {
                    load();
                }
            });
        }
    });
    view! {
        {move || data.get().filter(|d| d.ready).map(|d| {
            let practice = d.practice;
            view! {
                <div class="section no-print">
                    <h3>"Pay online"</h3>
                    <ErrorNote error=error/>
                    <Show when=move || sent.get()><p class="note-ok">"The link is on its way to the patient."</p></Show>
                    <div class="row">
                        <button class="btn" disabled=move || busy.get() on:click=move |_| ask("link", true)>"Send payment link"</button>
                        <button class="btn" disabled=move || busy.get() on:click=move |_| ask("upi_qr", false)>"Show UPI QR"</button>
                    </div>
                    {(d.fee > 0).then(|| view! { <p class="muted small">{format!("{} is added to the link for paying online. The QR has no fee.", rs(d.fee))}</p> })}
                    <ul class="moves">
                        {d.requests.into_iter().map(|r| {
                            let (id1, id2) = (r.id.clone(), r.id.clone());
                            let open = r.status == "created";
                            let (tone, word) = match r.status.as_str() {
                                "created" => ("info", "Waiting"),
                                "paid" => ("ok", "Paid"),
                                "expired" => ("", "Ended"),
                                _ => ("", "Cancelled"),
                            };
                            view! {
                                <li><span class="grow"><b>{format!("{} · {}", if r.kind == "link" { "Link" } else { "UPI QR" }, rs(r.amount))}</b>
                                        <div class="sub">{format!("{}{}", ago(r.created_at), r.receipt_no.clone().map(|n| format!(" · {n}")).unwrap_or_default())}</div>
                                        {r.url.clone().filter(|_| open).map(|u| view! { <div class="sub mono wrap">{u}</div> })}
                                        {(r.excess > 0).then(|| view! { <div class="sub late">{format!("{} was too much: refund it in Razorpay", rs(r.excess))}</div> })}
                                        {r.image_url.clone().filter(|_| open).map(|u| view! { <img class="pay-qr" src=u alt="UPI QR code for this bill"/> })}
                                    </span>
                                    <span class="row-end">
                                        <Badge tone=tone>{word}</Badge>
                                        {(open && practice).then(|| view! { <button class="btn small" disabled=move || busy.get() on:click=move |_| act(id1.clone(), "practice")>"Pretend it is paid"</button> })}
                                        {open.then(|| view! { <button class="btn small" disabled=move || busy.get() on:click=move |_| act(id2.clone(), "cancel")>"Cancel"</button> })}
                                    </span></li>
                            }
                        }).collect_view()}
                    </ul>
                </div>
            }
        })}
    }
}
