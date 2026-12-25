//! Cash drawer (mock-up docs/mockups/cash-and-payouts.html, port step 7c): open with the float, petty cash, what
//! should be in the drawer, close by counting. The accountant and admins also see every drawer of a day.

use super::bills::{role, today};
use super::bookings::day_text;
use super::settings::save;
use super::stock::get;
use crate::app::Ctx;
use crate::util::clock;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, parse_rupees, rs};
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::json;

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Shift {
    id: String,
    #[serde(default)]
    user_name: Option<String>,
    status: String,
    opening_float: i64,
    opened_at: i64,
    #[serde(default)]
    closed_at: Option<i64>,
    #[serde(default)]
    expected: Option<i64>,
    #[serde(default)]
    counted: Option<i64>,
    #[serde(default)]
    difference: Option<i64>,
    #[serde(default)]
    close_reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Move {
    kind: String,
    number: String,
    #[serde(default)]
    who: Option<String>,
    amount: i64,
    at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Expense {
    category: String,
    amount: i64,
    #[serde(default)]
    note: Option<String>,
    spent_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Drawer {
    #[serde(flatten)]
    shift: Shift,
    cash_in: i64,
    receipts: i64,
    given_back: i64,
    petty: i64,
    expected: i64,
    moves: Vec<Move>,
    expenses: Vec<Expense>,
}

const CATEGORIES: [&str; 6] = ["Tea and snacks", "Courier", "Stationery", "Cleaning", "Transport", "Other"];

#[component]
pub fn DrawerPage() -> impl IntoView {
    let all = role(&["accountant"]);
    let billing = expect_context::<Ctx>().session.with_untracked(|s| s.as_ref().is_some_and(|s| s.has("billing")));
    let tab = RwSignal::new("mine");
    view! {
        <div class="page">
            {all.then(|| view! {
                <div class="tabs no-print" role="radiogroup" aria-label="Show">
                    {[("mine", "My drawer"), ("all", "All drawers"), ("accounts", "Accounts")].into_iter().filter(|(k, _)| *k != "accounts" || billing).map(|(k, label)| view! {
                        <button class="tab" role="radio" aria-checked=move || (tab.get() == k).to_string() class:on=move || tab.get() == k on:click=move |_| tab.set(k)>{label}</button>
                    }).collect_view()}
                </div>
            })}
            {move || match tab.get() {
                "all" => view! { <AllDrawers/> }.into_any(),
                "accounts" => view! { <super::accounts::Accounts/> }.into_any(),
                _ => view! { <MyDrawer/> }.into_any(),
            }}
        </div>
    }
}

fn diff_text(d: i64) -> String {
    match d {
        0 => "Exact".into(),
        d if d < 0 => format!("Short by {}", rs(-d)),
        d => format!("Over by {}", rs(d)),
    }
}

#[component]
fn MyDrawer() -> impl IntoView {
    let data = RwSignal::new(None::<Option<Drawer>>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let float = RwSignal::new(String::new());
    let amount = RwSignal::new(String::new());
    let category = RwSignal::new(CATEGORIES[0].to_string());
    let note = RwSignal::new(String::new());
    let closing = RwSignal::new(false);
    let counted = RwSignal::new(String::new());
    let reason = RwSignal::new(String::new());
    let closed = RwSignal::new(None::<String>);
    let load = move || get("/cash/drawer".into(), data, error);
    Effect::new(move |_| load());
    let open = move |_| {
        let paise = parse_rupees(&float.get_untracked()).unwrap_or(0);
        save("/cash/drawer/open".into(), json!({"float": paise}), busy, error, move |_| {
            closed.set(None);
            load();
        });
    };
    let spend = move |_| {
        let Some(paise) = parse_rupees(&amount.get_untracked()) else {
            error.set(Some("Give the amount".into()));
            return;
        };
        let body = json!({"category": category.get_untracked(), "amount": paise, "note": note.get_untracked()});
        save("/cash/drawer/spend".into(), body, busy, error, move |_| {
            amount.set(String::new());
            note.set(String::new());
            load();
        });
    };
    let close = move |_| {
        let Some(paise) = parse_rupees(&counted.get_untracked()) else {
            error.set(Some("Count the cash and enter it".into()));
            return;
        };
        save("/cash/drawer/close".into(), json!({"counted": paise, "reason": reason.get_untracked()}), busy, error, move |v| {
            let d = v["difference"].as_i64().unwrap_or(0);
            closed.set(Some(format!("Drawer closed, counted {}, {}", rs(v["counted"].as_i64().unwrap_or(0)), diff_text(d))));
            closing.set(false);
            counted.set(String::new());
            reason.set(String::new());
            load();
        });
    };
    let gap = move || data.get().flatten().zip(parse_rupees(&counted.get())).map(|(d, c)| c - d.expected);
    view! {
        <ErrorNote error=error/>
        {move || closed.get().map(|t| view! { <p class="note-ok">{t}</p> })}
        {move || match data.get() {
            None => view! { <p class="muted">"Loading…"</p> }.into_any(),
            Some(None) => view! {
                <div class="panel section drawer-open">
                    <h2>"Your drawer is closed"</h2>
                    <p class="muted">"Open it with the cash you start with. Cash you take or give back is counted in it until you close it."</p>
                    <div class="field"><label for="dr-float">"Float (cash in the drawer now)"</label>
                        <input id="dr-float" class="input" inputmode="decimal" placeholder="e.g. 1000" prop:value=move || float.get() on:input=move |ev| float.set(event_target_value(&ev))/></div>
                    <div class="row-end"><button class="btn primary" disabled=move || busy.get() on:click=open>"Open drawer"</button></div>
                </div>
            }.into_any(),
            Some(Some(d)) => view! {
                <div class="panel section">
                    <div class="spread">
                        <p class="muted">{format!("Open since {}", clock(d.shift.opened_at))}</p>
                        <Show when=move || !closing.get()><button class="btn primary" on:click=move |_| closing.set(true)>"Close drawer…"</button></Show>
                    </div>
                </div>
                <dl class="strip">
                    <div><dt>"Float"</dt><dd class="num">{rs(d.shift.opening_float)}</dd></div>
                    <div><dt>{format!("Cash taken, {} receipt{}", d.receipts, if d.receipts == 1 { "" } else { "s" })}</dt><dd class="num">{rs(d.cash_in)}</dd></div>
                    <div><dt>"Given back"</dt><dd class="num">{format!("− {}", rs(d.given_back))}</dd></div>
                    <div><dt>"Petty cash"</dt><dd class="num">{format!("− {}", rs(d.petty))}</dd></div>
                    <div><dt>"Should be in the drawer"</dt><dd class="num">{rs(d.expected)}</dd></div>
                </dl>
                <Show when=move || closing.get()>
                    <div class="panel section"><div class="correct">
                        <h3>"Close drawer"</h3>
                        <div class="fields">
                            <div class="field"><label for="dr-count">"Counted cash"</label>
                                <input id="dr-count" class="input" inputmode="decimal" prop:value=move || counted.get() on:input=move |ev| counted.set(event_target_value(&ev))/></div>
                            <Show when=move || gap().is_some_and(|g| g != 0)>
                                <div class="field"><label for="dr-why">"Why is it different?"</label>
                                    <input id="dr-why" class="input" autocomplete="off" prop:value=move || reason.get() on:input=move |ev| reason.set(event_target_value(&ev))/></div>
                            </Show>
                        </div>
                        {move || gap().map(|g| view! { <p class=if g == 0 { "note-ok" } else { "note-bad" }>{diff_text(g)}</p> })}
                        <div class="row-end">
                            <button class="btn" on:click=move |_| closing.set(false)>"Cancel"</button>
                            <button class="btn primary" disabled=move || busy.get() on:click=close>"Close drawer"</button>
                        </div>
                    </div></div>
                </Show>
                <div class="collect-grid two">
                    <div class="panel">
                        <div class="section">
                            <h3>"Petty cash"</h3>
                            <div class="form-3">
                                <div class="field"><label for="pc-amt">"Amount"</label>
                                    <input id="pc-amt" class="input" inputmode="decimal" prop:value=move || amount.get() on:input=move |ev| amount.set(event_target_value(&ev))/></div>
                                <div class="field"><label for="pc-for">"For"</label>
                                    <select id="pc-for" class="input" on:change=move |ev| category.set(event_target_value(&ev))>
                                        {CATEGORIES.iter().map(|c| view! { <option value=*c>{*c}</option> }).collect_view()}
                                    </select></div>
                                <div class="field"><label for="pc-note">"Note"</label>
                                    <input id="pc-note" class="input" autocomplete="off" placeholder="Paid to" prop:value=move || note.get() on:input=move |ev| note.set(event_target_value(&ev))/></div>
                            </div>
                            <div class="row-end"><button class="btn" disabled=move || busy.get() on:click=spend>"Add"</button></div>
                        </div>
                        {d.expenses.into_iter().map(|e| view! {
                            <div class="li"><span class="grow">{e.category.clone()}<div class="sub">{format!("{}{}", e.note.clone().map(|n| format!("{n}, ")).unwrap_or_default(), clock(e.spent_at))}</div></span>
                                <b class="mono">{rs(e.amount)}</b></div>
                        }).collect_view()}
                    </div>
                    <div class="panel">
                        <div class="section"><h3>"Cash in this drawer"</h3></div>
                        {if d.moves.is_empty() {
                            view! { <p class="section muted">"No cash yet."</p> }.into_any()
                        } else {
                            d.moves.into_iter().map(|m| {
                                let back = m.kind == "back";
                                view! {
                                    <div class="li"><span class="grow"><span class="mono">{m.number.clone()}</span>
                                        <div class="sub">{format!("{}{}, {}", if back { "Given back, " } else { "" }, m.who.clone().filter(|w| !w.is_empty()).unwrap_or_else(|| "Walk-in".into()), clock(m.at))}</div></span>
                                        <b class="mono" class:neg=back>{if back { format!("− {}", rs(m.amount)) } else { rs(m.amount) }}</b></div>
                                }
                            }).collect_view().into_any()
                        }}
                    </div>
                </div>
            }.into_any(),
        }}
    }
}

#[component]
fn AllDrawers() -> impl IntoView {
    let day = RwSignal::new(today());
    let data = RwSignal::new(None::<Vec<Shift>>);
    let error = RwSignal::new(None::<String>);
    Effect::new(move |_| get(format!("/cash/drawers?day={}", day.get()), data, error));
    let admin = role(&[]);
    let rule = RwSignal::new(json!({}));
    let busy = RwSignal::new(false);
    if admin {
        let got = RwSignal::new(None::<serde_json::Value>);
        get("/cash/rule".into(), got, error);
        Effect::new(move |_| {
            if let Some(v) = got.get() {
                rule.set(v);
            }
        });
    }
    view! {
        <div class="bill-filters">
            <label class="inline-field">"Day"<input class="input" type="date" prop:value=move || day.get() on:change=move |ev| day.set(event_target_value(&ev))/></label>
            <span class="muted">{move || day_text(&day.get())}</span>
        </div>
        {admin.then(|| view! {
            <label class="check">
                <input type="checkbox" prop:checked=move || rule.with(|r| r["needs_drawer"] == json!(true)) disabled=move || busy.get()
                    on:change=move |ev| save("/cash/rule".into(), json!({"needs_drawer": event_target_checked(&ev)}), busy, error, move |v| rule.set(v))/>
                "Staff must open their drawer before they take or give back cash"
            </label>
        })}
        <ErrorNote error=error/>
        {move || match data.get() {
            None => view! { <p class="muted">"Loading…"</p> }.into_any(),
            Some(v) if v.is_empty() => view! { <Empty title="No drawers opened" hint="Drawers show here once someone opens one."/> }.into_any(),
            Some(v) => view! {
                <div class="panel table-wrap"><table class="grid">
                    <thead><tr><th>"Who"</th><th class="hide-sm">"Opened"</th><th class="num hide-sm">"Float"</th><th class="num">"Should have"</th><th class="num">"Counted"</th><th>"Result"</th></tr></thead>
                    <tbody>
                        {v.into_iter().map(|s| view! {
                            <tr>
                                <td>{s.user_name.clone().unwrap_or_default()}<div class="sub only-sm">{clock(s.opened_at)}</div></td>
                                <td class="hide-sm">{format!("{}{}", clock(s.opened_at), s.closed_at.map(|c| format!(" – {}", clock(c))).unwrap_or_default())}</td>
                                <td class="num hide-sm">{rs(s.opening_float)}</td>
                                <td class="num">{s.expected.map(rs)}</td>
                                <td class="num">{s.counted.map(rs)}</td>
                                <td>{if s.status == "open" {
                                    view! { <Badge tone="info">"Open"</Badge> }.into_any()
                                } else {
                                    let d = s.difference.unwrap_or(0);
                                    view! { <Badge tone=if d == 0 { "ok" } else { "bad" }>{diff_text(d)}</Badge>
                                        {s.close_reason.clone().map(|r| view! { <div class="sub">{r}</div> })} }.into_any()
                                }}</td>
                            </tr>
                        }).collect_view()}
                    </tbody>
                </table></div>
            }.into_any(),
        }}
    }
}
