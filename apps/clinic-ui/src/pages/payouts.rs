//! Doctors' revenue share and payouts (mock-up docs/mockups/cash-and-payouts.html, port step 7c): who is owed what,
//! a doctor's statement and Pay, past payouts, and the share rules.

use super::bills::{method_label, today};
use super::bookings::day_text;
use super::settings::save;
use super::stock::get;
use crate::util::ago;
use clinicflow_ui_kit::{Empty, ErrorNote, Icon, initials, parse_rupees, rs};
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::json;

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Due {
    practitioner_id: String,
    #[serde(default)]
    name: Option<String>,
    lines: i64,
    taken_back: i64,
    amount: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Line {
    kind: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    invoice_no: Option<String>,
    #[serde(default)]
    patient_name: Option<String>,
    #[serde(default)]
    refund_no: Option<String>,
    #[serde(default)]
    rule_kind: Option<String>,
    #[serde(default)]
    rule_value: Option<i64>,
    base: i64,
    amount: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Payout {
    id: String,
    payout_no: String,
    #[serde(default)]
    practitioner_name: Option<String>,
    upto: String,
    lines: i64,
    amount: i64,
    method_code: String,
    #[serde(default)]
    reference: Option<String>,
    #[serde(default)]
    paid_by_name: Option<String>,
    paid_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct PayoutDetail {
    #[serde(flatten)]
    payout: Payout,
    items: Vec<Line>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Rule {
    id: String,
    #[serde(default)]
    practitioner_name: Option<String>,
    #[serde(default)]
    service_name: Option<String>,
    kind: String,
    value: i64,
    effective_from: String,
    #[serde(default)]
    effective_to: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Named {
    id: String,
    name: String,
}

fn share_text(kind: &str, value: i64) -> String {
    if kind == "fixed" {
        format!("{} each", rs(value))
    } else if value % 100 == 0 {
        format!("{} %", value / 100)
    } else {
        format!("{}.{:02} %", value / 100, value % 100)
    }
}

fn line_view(l: Line) -> impl IntoView {
    let back = l.kind == "taken_back";
    let how = match (l.rule_kind.as_deref(), l.rule_value) {
        (Some(k), Some(v)) if !back => format!(", {} of {}", share_text(k, v), rs(l.base)),
        _ => String::new(),
    };
    let sub = if back {
        format!("{}, given back on {}", l.refund_no.clone().unwrap_or_default(), l.invoice_no.clone().unwrap_or_default())
    } else {
        format!("{}, {}{}", l.invoice_no.clone().unwrap_or_default(), l.patient_name.clone().unwrap_or_default(), how)
    };
    view! {
        <div class="li"><span class="grow">{if back { "Taken back".to_string() } else { l.description.clone().unwrap_or_default() }}<div class="sub">{sub}</div></span>
            <b class="mono" class:neg=back>{if back { format!("− {}", rs(-l.amount)) } else { rs(l.amount) }}</b></div>
    }
}

#[component]
pub fn PayoutsPage() -> impl IntoView {
    let tab = RwSignal::new("owed");
    view! {
        <div class="page">
            <div class="tabs" role="radiogroup" aria-label="Show">
                {[("owed", "Owed to doctors"), ("paid", "Paid"), ("shares", "Shares")].into_iter().map(|(k, label)| view! {
                    <button class="tab" role="radio" aria-checked=move || (tab.get() == k).to_string() class:on=move || tab.get() == k on:click=move |_| tab.set(k)>{label}</button>
                }).collect_view()}
            </div>
            {move || match tab.get() {
                "paid" => view! { <Paid/> }.into_any(),
                "shares" => view! { <Shares/> }.into_any(),
                _ => view! { <Owed/> }.into_any(),
            }}
        </div>
    }
}

#[component]
fn Owed() -> impl IntoView {
    let upto = RwSignal::new(today());
    let data = RwSignal::new(None::<Vec<Due>>);
    let error = RwSignal::new(None::<String>);
    let open = RwSignal::new(None::<Due>);
    let done = RwSignal::new(None::<String>);
    let load = move || get(format!("/payouts/due?upto={}", upto.get_untracked()), data, error);
    Effect::new(move |_| {
        upto.track();
        open.set(None);
        load();
    });
    view! {
        <div class="bill-filters">
            <label class="inline-field">"Up to"<input class="input" type="date" prop:value=move || upto.get() on:change=move |ev| upto.set(event_target_value(&ev))/></label>
            <span class="muted">"Shares of bills paid up to this day"</span>
        </div>
        <ErrorNote error=error/>
        {move || done.get().map(|t| view! { <p class="note-ok">{t}</p> })}
        <div class="lab-split" style="--cols:minmax(200px,2fr) 110px 150px 150px" class:has-open=move || open.get().is_some()>
            <div class="panel lab-list">
                {move || match data.get() {
                    None => view! { <p class="section muted">"Loading…"</p> }.into_any(),
                    Some(v) if v.is_empty() => view! { <Empty title="Nothing owed" hint="Doctors earn a share when a bill with their name is paid. Set shares under Shares."/> }.into_any(),
                    Some(v) => view! {
                        <div class="thead" aria-hidden="true"><span>"Doctor"</span><span class="end">"Bill lines"</span><span class="end">"Taken back"</span><span class="end">"Owed"</span></div>
                        <div class="list" role="list">
                            {v.into_iter().map(|d| {
                                let (pick, id2) = (d.clone(), d.practitioner_id.clone());
                                view! {
                                    <button class="li trow" role="listitem" class:sel=move || open.get().is_some_and(|o| o.practitioner_id == id2)
                                        on:click=move |_| { done.set(None); open.set(Some(pick.clone())); }>
                                        <span class="who-cell grow"><span class="avatar" aria-hidden="true">{initials(d.name.as_deref().unwrap_or_default())}</span>
                                            <span class="grow"><strong>{d.name.clone().unwrap_or_default()}</strong>
                                                <div class="sub side">{format!("{} bill line{}", d.lines, if d.lines == 1 { "" } else { "s" })}</div></span></span>
                                        <span class="x end num">{d.lines}</span>
                                        <span class="x end num">{if d.taken_back > 0 { rs(d.taken_back) } else { "—".into() }}</span>
                                        <b class="end num" class:neg=d.amount < 0>{rs(d.amount)}</b>
                                    </button>
                                }
                            }).collect_view()}
                        </div>
                    }.into_any(),
                }}
            </div>
            {move || open.get().map(|d| view! {
                <Statement due=d upto=upto.get_untracked() close=Callback::new(move |_| open.set(None))
                    paid=Callback::new(move |t: String| { done.set(Some(t)); open.set(None); load(); })/>
            })}
        </div>
    }
}

#[component]
fn Statement(due: Due, upto: String, close: Callback<()>, paid: Callback<String>) -> impl IntoView {
    let lines = RwSignal::new(None::<Vec<Line>>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let method = RwSignal::new("bank".to_string());
    let reference = RwSignal::new(String::new());
    let (id, upto) = (StoredValue::new(due.practitioner_id.clone()), StoredValue::new(upto));
    get(format!("/payouts/statement?practitioner_id={}&upto={}", id.get_value(), upto.get_value()), lines, error);
    let amount = due.amount;
    let name = due.name.clone().unwrap_or_default();
    let pay = move |_| {
        let body =
            json!({"practitioner_id": id.get_value(), "upto": upto.get_value(), "method": method.get_untracked(), "reference": reference.get_untracked()});
        save("/payouts".into(), body, busy, error, move |v| {
            paid.run(format!("Paid {}, {}", rs(v["amount"].as_i64().unwrap_or(0)), v["payout_no"].as_str().unwrap_or_default()));
        });
    };
    view! {
        <div class="panel lab-order">
            <button class="btn small ghost only-phone" on:click=move |_| close.run(())><Icon name="back"/>"Everyone"</button>
            <div class="section spread">
                <div><h2>{name}</h2><p class="muted">{format!("Up to {}", day_text(&upto.get_value()))}</p></div>
                <div class="stock-big"><b>{rs(amount)}</b><span>"owed"</span></div>
            </div>
            <ErrorNote error=error/>
            {move || lines.get().map(|v| v.into_iter().map(line_view).collect_view())}
            {(amount > 0).then(|| view! {
                <div class="section">
                    <div class="fields">
                        <div class="field"><label for="po-how">"Paid by"</label>
                            <select id="po-how" class="input" on:change=move |ev| method.set(event_target_value(&ev))>
                                <option value="bank" selected=true>"Bank transfer / cheque"</option><option value="upi">"UPI"</option><option value="cash">"Cash"</option>
                            </select></div>
                        <div class="field"><label for="po-ref">"Reference"</label>
                            <input id="po-ref" class="input" autocomplete="off" placeholder="NEFT / UTR / cheque no." prop:value=move || reference.get() on:input=move |ev| reference.set(event_target_value(&ev))/></div>
                    </div>
                    <div class="row-end">
                        <button class="btn" on:click=|_| { let _ = web_sys::window().map(|w| w.print()); }>"Print statement"</button>
                        <button class="btn primary" disabled=move || busy.get() on:click=pay>{format!("Pay {}", rs(amount))}</button>
                    </div>
                </div>
            })}
            {(amount <= 0).then(|| view! { <p class="section muted">"More was taken back than earned. It comes off this doctor's next payout."</p> })}
        </div>
    }
}

#[component]
fn Paid() -> impl IntoView {
    let data = RwSignal::new(None::<Vec<Payout>>);
    let error = RwSignal::new(None::<String>);
    let open = RwSignal::new(None::<String>);
    get("/payouts".into(), data, error);
    view! {
        <ErrorNote error=error/>
        <div class="lab-split" style="--cols:minmax(200px,2fr) minmax(150px,1.2fr) minmax(140px,1fr) minmax(110px,1fr) 140px" class:has-open=move || open.get().is_some()>
            <div class="panel lab-list">
                {move || match data.get() {
                    None => view! { <p class="section muted">"Loading…"</p> }.into_any(),
                    Some(v) if v.is_empty() => view! { <Empty title="No payouts yet"/> }.into_any(),
                    Some(v) => view! {
                        <div class="thead" aria-hidden="true"><span>"Doctor"</span><span>"Payout no."</span><span>"Paid by"</span><span>"When"</span><span class="end">"Amount"</span></div>
                        <div class="list" role="list">
                            {v.into_iter().map(|p| {
                                let (id, id2) = (p.id.clone(), p.id.clone());
                                view! {
                                    <button class="li trow" role="listitem" class:sel=move || open.get().as_deref() == Some(id2.as_str()) on:click=move |_| open.set(Some(id.clone()))>
                                        <span class="who-cell grow"><span class="avatar" aria-hidden="true">{initials(p.practitioner_name.as_deref().unwrap_or_default())}</span>
                                            <span class="grow"><strong>{p.practitioner_name.clone().unwrap_or_default()}</strong>
                                                <div class="sub side">{format!("{}, {}", method_label(&p.method_code), ago(p.paid_at))}</div></span></span>
                                        <span class="x mono">{p.payout_no.clone()}</span>
                                        <span class="x">{method_label(&p.method_code)}</span>
                                        <span class="x">{ago(p.paid_at)}</span>
                                        <b class="end num">{rs(p.amount)}</b>
                                    </button>
                                }
                            }).collect_view()}
                        </div>
                    }.into_any(),
                }}
            </div>
            {move || open.get().map(|id| view! { <PayoutPanel id=id close=Callback::new(move |_| open.set(None))/> })}
        </div>
    }
}

#[component]
fn PayoutPanel(id: String, close: Callback<()>) -> impl IntoView {
    let data = RwSignal::new(None::<PayoutDetail>);
    let error = RwSignal::new(None::<String>);
    get(format!("/payouts/{id}"), data, error);
    view! {
        <div class="panel lab-order">
            <button class="btn small ghost only-phone" on:click=move |_| close.run(())><Icon name="back"/>"All payouts"</button>
            <ErrorNote error=error/>
            {move || data.get().map(|d| {
                let p = d.payout.clone();
                view! {
                    <div class="section spread">
                        <div><h2 class="mono">{p.payout_no.clone()}</h2>
                            <p class="muted">{format!("{}, up to {}, {}{}{}", p.practitioner_name.clone().unwrap_or_default(), day_text(&p.upto), method_label(&p.method_code),
                                p.reference.clone().map(|r| format!(", ref {r}")).unwrap_or_default(), p.paid_by_name.clone().map(|u| format!(", by {u}")).unwrap_or_default())}</p></div>
                        <div class="stock-big"><b>{rs(p.amount)}</b><span>{format!("{} lines", p.lines)}</span></div>
                    </div>
                    {d.items.into_iter().map(line_view).collect_view()}
                    <div class="section row-end"><button class="btn" on:click=|_| { let _ = web_sys::window().map(|w| w.print()); }>"Print"</button></div>
                }
            })}
        </div>
    }
}

#[component]
fn Shares() -> impl IntoView {
    let data = RwSignal::new(None::<Vec<Rule>>);
    let doctors = RwSignal::new(None::<Vec<Named>>);
    let services = RwSignal::new(None::<Vec<Named>>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let doctor = RwSignal::new(String::new());
    let service = RwSignal::new(String::new());
    let kind = RwSignal::new("percent".to_string());
    let value = RwSignal::new(String::new());
    let from = RwSignal::new(today());
    let load = move || get("/payouts/rules".into(), data, error);
    load();
    get("/practitioners".into(), doctors, error);
    get("/billing/services".into(), services, error);
    let add = move |_| {
        // parse_rupees gives hundredths: 70 → 7000, which is also hundredths of a percent.
        let Some(n) = parse_rupees(&value.get_untracked()) else {
            error.set(Some(if kind.get_untracked() == "percent" { "Give the percent".into() } else { "Give the amount".into() }));
            return;
        };
        let body = json!({"practitioner_id": doctor.get_untracked(), "service_id": service.get_untracked(), "kind": kind.get_untracked(), "value": n, "effective_from": from.get_untracked()});
        save("/payouts/rules".into(), body, busy, error, move |_| {
            value.set(String::new());
            load();
        });
    };
    let stop = move |id: String| save(format!("/payouts/rules/{id}/end"), json!({}), busy, error, move |_| load());
    view! {
        <ErrorNote error=error/>
        <div class="panel section">
            <h3>"Add a share"</h3>
            <div class="fields">
                <div class="field"><label for="sh-doc">"Doctor"</label>
                    <select id="sh-doc" class="input" on:change=move |ev| doctor.set(event_target_value(&ev))>
                        <option value="">"Pick the doctor"</option>
                        {move || doctors.get().unwrap_or_default().into_iter().map(|d| view! { <option value=d.id.clone()>{d.name.clone()}</option> }).collect_view()}
                    </select></div>
                <div class="field"><label for="sh-svc">"For"</label>
                    <select id="sh-svc" class="input" on:change=move |ev| service.set(event_target_value(&ev))>
                        <option value="">"All services"</option>
                        {move || services.get().unwrap_or_default().into_iter().map(|s| view! { <option value=s.id.clone()>{s.name.clone()}</option> }).collect_view()}
                    </select></div>
                <div class="field"><label for="sh-kind">"Share"</label>
                    <select id="sh-kind" class="input" on:change=move |ev| kind.set(event_target_value(&ev))>
                        <option value="percent">"Percent of the bill line"</option><option value="fixed">"Fixed amount each"</option>
                    </select></div>
                <div class="field"><label for="sh-val">{move || if kind.get() == "percent" { "Percent" } else { "Amount (₹)" }}</label>
                    <input id="sh-val" class="input" inputmode="decimal" placeholder=move || if kind.get() == "percent" { "e.g. 70" } else { "e.g. 100" }
                        prop:value=move || value.get() on:input=move |ev| value.set(event_target_value(&ev))/></div>
                <div class="field"><label for="sh-from">"From"</label>
                    <input id="sh-from" class="input" type="date" prop:value=move || from.get() on:change=move |ev| from.set(event_target_value(&ev))/></div>
            </div>
            <p class="muted small">"A share for one service wins over one for all services. A new share replaces an older one from its date."</p>
            <div class="row-end"><button class="btn primary" disabled=move || busy.get() on:click=add>"Add share"</button></div>
        </div>
        {move || match data.get() {
            None => view! { <p class="muted">"Loading…"</p> }.into_any(),
            Some(v) if v.is_empty() => view! { <Empty title="No shares yet" hint="Add one above. Without a share a doctor earns nothing from bills."/> }.into_any(),
            Some(v) => view! {
                <div class="panel table-wrap"><table class="grid">
                    <thead><tr><th>"Doctor"</th><th>"For"</th><th class="num">"Share"</th><th class="hide-sm">"From"</th><th></th></tr></thead>
                    <tbody>
                        {v.into_iter().map(|r| {
                            let id = r.id.clone();
                            let ended = r.effective_to.is_some();
                            view! {
                                <tr class:muted=ended>
                                    <td>{r.practitioner_name.clone().unwrap_or_default()}</td>
                                    <td>{r.service_name.clone().unwrap_or_else(|| "All services".into())}</td>
                                    <td class="num">{share_text(&r.kind, r.value)}</td>
                                    <td class="hide-sm">{format!("{}{}", day_text(&r.effective_from), r.effective_to.clone().map(|t| format!(" – {}", day_text(&t))).unwrap_or_default())}</td>
                                    <td class="num">{(!ended).then(|| view! { <button class="btn small" on:click=move |_| stop(id.clone())>"Stop"</button> })}</td>
                                </tr>
                            }
                        }).collect_view()}
                    </tbody>
                </table></div>
            }.into_any(),
        }}
    }
}
