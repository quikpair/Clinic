//! Expenses (doc 14): bills to approve and to pay, what was paid, where it went, and the bills that come every month.

use super::bills::today;
use super::bookings::day_text;
use super::settings::{Sheet, get_str, loading, opts, save, select, text, text_with, tick};
use super::stock::get;
use crate::api::{self, Data, q};
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Filter, FilterBar, parse_rupees, rs};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Expense {
    id: String,
    clinic_id: String,
    clinic_name: Option<String>,
    category: String,
    paid_to: Option<String>,
    amount: i64,
    gst_amount: Option<i64>,
    note: Option<String>,
    bill_no: Option<String>,
    bill_day: Option<String>,
    due_day: Option<String>,
    status: String,
    source: String,
    payment_account_id: Option<String>,
    cash_shift_id: Option<String>,
    spent_at: i64,
    by_name: Option<String>,
    cancel_reason: Option<String>,
    document_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Sum {
    name: String,
    amount: i64,
    before: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Board {
    rows: Vec<Expense>,
    spent: i64,
    before: i64,
    to_pay: i64,
    overdue: i64,
    to_approve: i64,
    by_category: Vec<Sum>,
    owed: Vec<Sum>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Named {
    id: String,
    name: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Setup {
    categories: Vec<String>,
    approve_above: i64,
    accounts: Vec<Named>,
    clinics: Vec<Named>,
    payees: Vec<String>,
    drawer: bool,
    approver: bool,
    admin: bool,
    clinic: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Monthly {
    id: String,
    clinic_id: String,
    clinic_name: Option<String>,
    category: String,
    paid_to: Option<String>,
    amount: i64,
    gst_amount: Option<i64>,
    note: Option<String>,
    due_date: i64,
    is_active: i64,
}

fn plain(paise: i64) -> String {
    if paise % 100 == 0 { (paise / 100).to_string() } else { format!("{}.{:02}", paise / 100, paise % 100) }
}

fn pairs(list: &[Named]) -> Vec<(String, String)> {
    list.iter().map(|n| (n.id.clone(), n.name.clone())).collect()
}

fn same(list: &[String]) -> Vec<(String, String)> {
    list.iter().map(|c| (c.clone(), c.clone())).collect()
}

fn state(e: &Expense) -> (&'static str, String) {
    match e.status.as_str() {
        "to_approve" => ("warn", "To approve".into()),
        "to_pay" => match &e.due_day {
            Some(d) if *d < today() => ("bad", format!("Was due {}", day_text(d))),
            Some(d) => ("warn", format!("Pay by {}", day_text(d))),
            None => ("warn", "To pay".into()),
        },
        "cancelled" => ("muted", "Cancelled".into()),
        _ => ("ok", "Paid".into()),
    }
}

/// Where the money comes from: the accounts, and one's own open drawer.
fn sources(s: &Setup) -> Vec<(String, String)> {
    let mut v = vec![];
    if s.drawer {
        v.push(("drawer".to_string(), "Cash from my drawer".to_string()));
    }
    v.extend(pairs(&s.accounts));
    v
}

#[derive(Clone, PartialEq)]
enum Open {
    No,
    New,
    See(Box<Expense>),
}

#[component]
pub fn ExpensesPage() -> impl IntoView {
    let setup = RwSignal::new(None::<Setup>);
    let error = RwSignal::new(None::<String>);
    let tab = RwSignal::new("list");
    let again = RwSignal::new(0);
    Effect::new(move |_| {
        again.track();
        get("/expenses/setup".into(), setup, error);
    });
    view! {
        <div class="page">
            <ErrorNote error=error/>
            {move || setup.get().map(|s| {
                let admin = s.admin;
                let s = StoredValue::new(s);
                let changed = Callback::new(move |()| again.update(|n| *n += 1));
                view! {
                    <div class="tabs no-print" role="radiogroup" aria-label="Show">
                        {[("list", "Expenses"), ("monthly", "Monthly bills"), ("rules", "Settings")].into_iter().filter(|(k, _)| *k != "rules" || admin).map(|(k, label)| view! {
                            <button class="tab" role="radio" aria-checked=move || (tab.get() == k).to_string() class:on=move || tab.get() == k on:click=move |_| tab.set(k)>{label}</button>
                        }).collect_view()}
                    </div>
                    {move || match tab.get() {
                        "monthly" => view! { <MonthlyBills setup=s.get_value()/> }.into_any(),
                        "rules" => view! { <Rules setup=s.get_value() changed=changed/> }.into_any(),
                        _ => view! { <List setup=s.get_value() changed=changed/> }.into_any(),
                    }}
                }
            })}
        </div>
    }
}

#[component]
fn List(setup: Setup, changed: Callback<()>) -> impl IntoView {
    let board = RwSignal::new(None::<Board>);
    let error = RwSignal::new(None::<String>);
    let open = RwSignal::new(Open::No);
    let find = RwSignal::new(String::new());
    let (status, category, clinic) = (RwSignal::new(String::new()), RwSignal::new(String::new()), RwSignal::new(String::new()));
    let from = RwSignal::new(format!("{}-01", today().get(..7).unwrap_or("")));
    let to = RwSignal::new(today());
    let url = move || {
        format!(
            "/expenses?from={}&to={}&status={}&category={}&clinic={}&q={}",
            from.get(),
            to.get(),
            status.get(),
            q(&category.get()),
            q(&clinic.get()),
            q(&find.get())
        )
    };
    let load = move || get(untrack(url), board, error);
    Effect::new(move |_| {
        url();
        error.set(None);
        load();
    });
    crate::live::refresh(&["expenses", "recurring_expenses"], 120, load);
    let kinds: Vec<(String, String)> = std::iter::once((String::new(), "All categories".to_string()))
        .chain(same(&setup.categories))
        .chain(opts(&[("Salaries", "Salaries"), ("Staff advances", "Staff advances")]))
        .collect();
    let clinics: Vec<(String, String)> = std::iter::once((String::new(), "All clinics".to_string())).chain(pairs(&setup.clinics)).collect();
    let many = setup.clinics.len() > 1;
    let states = Signal::derive(|| opts(&[("", "All"), ("open", "Not paid yet"), ("paid", "Paid"), ("cancelled", "Cancelled")]));
    let setup = StoredValue::new(setup);
    view! {
        <ErrorNote error=error/>
        {move || board.get().map(|b| view! {
            <dl class="strip">
                <div><dt>"Paid in these days"</dt><dd class="num">{rs(b.spent)}</dd></div>
                <div><dt>"Same number of days before"</dt><dd class="num">{rs(b.before)}</dd></div>
                <div><dt>"To pay"</dt><dd class="num">{rs(b.to_pay)}</dd></div>
                <div><dt>"Overdue"</dt><dd class="num" class:bad=b.overdue != 0>{rs(b.overdue)}</dd></div>
                {(b.to_approve != 0).then(|| view! { <div><dt>"To approve"</dt><dd class="num">{rs(b.to_approve)}</dd></div> })}
            </dl>
        })}
        <FilterBar filters=vec![
            Filter::choice("Status", status, states),
            Filter::choice("Category", category, Signal::derive(move || kinds.clone())),
            Filter::choice("Clinic", clinic, Signal::derive(move || clinics.clone())).when(Signal::derive(move || many)),
            Filter::day("From", from),
            Filter::day("To", to),
        ]>
            <input class="input" type="search" placeholder="Paid to, note or bill no." aria-label="Search expenses" prop:value=move || find.get() on:input=move |ev| find.set(event_target_value(&ev))/>
            <button class="btn primary" on:click=move |_| open.set(Open::New)>"Add expense"</button>
        </FilterBar>
        <div class="panel">
            {move || match board.get() {
                None => loading(),
                Some(b) if b.rows.is_empty() => view! { <Empty title="No expenses here" hint="Add what the clinic paid, or a bill it has to pay."/> }.into_any(),
                Some(b) => view! { <div class="list">{b.rows.into_iter().map(|e| {
                    let (tone, words) = state(&e);
                    let first = e.paid_to.clone().unwrap_or_else(|| e.category.clone());
                    let paid = e.status == "paid";
                    let more = [
                        e.paid_to.as_ref().map(|_| e.category.clone()),
                        (!paid).then(|| e.bill_no.as_ref().map(|n| format!("Bill {n}"))).flatten(),
                        many.then(|| e.clinic_name.clone()).flatten(),
                        (e.source == "drawer").then(|| "Petty cash".to_string()),
                        e.note.clone(),
                    ].into_iter().flatten().collect::<Vec<_>>().join(", ");
                    let day = day_text(&super::bills::day_of(e.spent_at));
                    let see = e.clone();
                    view! {
                        <button class="li" on:click=move |_| open.set(Open::See(Box::new(see.clone())))>
                            <span class="grow"><strong>{first}</strong><div class="sub">{more}</div></span>
                            <span class="right"><b class="mono">{rs(e.amount)}</b>
                                {if paid { view! { <span class="sub">{day}</span> }.into_any() } else { view! { <Badge tone=tone>{words}</Badge> }.into_any() }}
                            </span>
                        </button>
                    }
                }).collect_view()}</div> }.into_any(),
            }}
        </div>
        {move || board.get().filter(|b| !b.by_category.is_empty() || !b.owed.is_empty()).map(|b| view! {
            <div class="collect-grid two">
                {(!b.by_category.is_empty()).then(|| view! { <div class="panel"><div class="table-wrap"><table class="grid">
                    <thead><tr><th>"Where it went"</th><th class="num">"These days"</th><th class="num">"Before"</th></tr></thead>
                    <tbody>{b.by_category.into_iter().map(|s| view! { <tr><td>{s.name}</td><td class="num">{rs(s.amount)}</td><td class="num">{rs(s.before)}</td></tr> }).collect_view()}</tbody>
                </table></div></div> })}
                {(!b.owed.is_empty()).then(|| view! { <div class="panel"><div class="table-wrap"><table class="grid">
                    <thead><tr><th>"Still to pay"</th><th class="num">"Amount"</th></tr></thead>
                    <tbody>{b.owed.into_iter().map(|s| view! { <tr><td>{s.name}</td><td class="num">{rs(s.amount)}</td></tr> }).collect_view()}</tbody>
                </table></div></div> })}
            </div>
        })}
        {move || {
            let close = Callback::new(move |()| open.set(Open::No));
            let done = Callback::new(move |()| { open.set(Open::No); load(); changed.run(()); });
            match open.get() {
                Open::No => ().into_any(),
                Open::New => view! { <Form setup=setup.get_value() old=None on_close=close done=done/> }.into_any(),
                Open::See(e) => view! { <See setup=setup.get_value() e=*e on_close=close done=done/> }.into_any(),
            }
        }}
    }
}

/// Send the photo, then finish. The expense itself is already saved, so a failed photo says so.
fn send_photo(id: String, f: web_sys::File, busy: RwSignal<bool>, error: RwSignal<Option<String>>, done: Callback<()>) {
    busy.set(true);
    spawn_local(async move {
        match api::upload::<Data<Value>>(&format!("/expenses/{id}/photo"), &f).await {
            Ok(_) => done.run(()),
            Err(e) => error.set(Some(format!("The expense is saved, but not the photo: {e}"))),
        }
        busy.set(false);
    });
}

#[component]
fn PhotoField(file: RwSignal<Option<web_sys::File>, LocalStorage>) -> impl IntoView {
    view! {
        <label class="drop-file">
            <input type="file" accept="application/pdf,image/*" on:change=move |ev| {
                let input: web_sys::HtmlInputElement = event_target(&ev);
                file.set(input.files().and_then(|l| l.get(0)));
            }/>
            <strong>{move || file.with(|f| f.as_ref().map(|f| f.name()).unwrap_or_else(|| "Photo of the bill (optional)".into()))}</strong>
            <span class="muted small">"PDF or image, up to 20 MB"</span>
        </label>
    }
}

/// Rupees typed in `key` become paise; empty becomes null.
fn paise(body: &mut Value, key: &str) -> Result<(), ()> {
    let given = body[key].as_str().unwrap_or("").trim().to_owned();
    body[key] = if given.is_empty() { Value::Null } else { json!(parse_rupees(&given).ok_or(())?) };
    Ok(())
}

#[component]
fn Form(setup: Setup, old: Option<Expense>, on_close: Callback<()>, done: Callback<()>) -> impl IntoView {
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let file = RwSignal::new_local(None::<web_sys::File>);
    let from = sources(&setup);
    let clinic =
        setup.clinic.clone().filter(|c| setup.clinics.iter().any(|x| x.id == *c)).or_else(|| setup.clinics.first().map(|c| c.id.clone())).unwrap_or_default();
    let id = old.as_ref().map(|e| e.id.clone());
    let paid = old.as_ref().is_some_and(|e| e.status == "paid");
    let new = old.is_none();
    let mut kinds = same(&setup.categories);
    if let Some(e) = &old
        && !setup.categories.contains(&e.category)
    {
        kinds.push((e.category.clone(), e.category.clone()));
    }
    let form = RwSignal::new(match &old {
        Some(e) => json!({
            "clinic_id": e.clinic_id, "category": e.category, "paid_to": e.paid_to, "amount": plain(e.amount), "gst_amount": e.gst_amount.map(plain),
            "note": e.note, "bill_no": e.bill_no, "bill_day": e.bill_day, "due_day": e.due_day,
        }),
        None => json!({
            "clinic_id": clinic, "category": setup.categories.first(), "amount": "", "gst_amount": "", "paid_to": "", "note": "", "bill_no": "",
            "bill_day": "", "due_day": "", "when": "now", "account": from.first().map(|f| f.0.clone()), "day": today(),
        }),
    });
    let later = move || form.with(|f| f["when"] == "later");
    let go = move |_| {
        let mut body: Value = form.get_untracked();
        if paise(&mut body, "amount").is_err() || body["amount"].is_null() {
            error.set(Some("Give the amount".into()));
            return;
        }
        if paise(&mut body, "gst_amount").is_err() {
            error.set(Some("Give the GST in rupees, or leave it empty".into()));
            return;
        }
        if new && body["when"] == "now" {
            body["pay"] = json!({"account": body["account"], "day": body["day"]});
        }
        let path = id.as_ref().map(|i| format!("/expenses/{i}")).unwrap_or_else(|| "/expenses".into());
        save(path, body, busy, error, move |v| match file.get_untracked() {
            Some(f) => send_photo(v["id"].as_str().unwrap_or_default().to_owned(), f, busy, error, done),
            None => done.run(()),
        });
    };
    let names = super::settings::next_id();
    let name_box = super::settings::next_id();
    let accounts = StoredValue::new(from);
    let one_clinic = setup.clinics.len() < 2;
    let clinics = pairs(&setup.clinics);
    let limit = setup.approve_above;
    let asks = move || limit > 0 && !setup.approver && parse_rupees(&get_str(form, "amount")).is_some_and(|a| a > limit);
    view! {
        <Sheet title=if new { "Add expense" } else { "Change expense" } on_close=on_close>
            <div class="sheet-body">
                <ErrorNote error=error/>
                {(!one_clinic).then(|| select("Clinic", form, "clinic_id", clinics))}
                {select("What for", form, "category", kinds)}
                {if paid {
                    view! { <p class="muted small">{format!("{}, already paid. To change the amount, cancel it and add it again.", rs(old.as_ref().map(|e| e.amount).unwrap_or(0)))}</p> }.into_any()
                } else {
                    text("Amount in rupees", form, "amount").into_any()
                }}
                <div class="field">
                    <label for=name_box.clone()>"Paid to (optional)"</label>
                    <input id=name_box class="input" autocomplete="off" list=names.clone() prop:value=move || get_str(form, "paid_to")
                        on:input=move |ev| form.update(|f| f["paid_to"] = json!(event_target_value(&ev)))/>
                    <datalist id=names>{setup.payees.into_iter().map(|p| view! { <option value=p/> }).collect_view()}</datalist>
                </div>
                {new.then(|| select("Paid?", form, "when", opts(&[("now", "Paid already"), ("later", "To pay later")])))}
                {move || (new && !later()).then(|| view! {
                    {select("Paid from", form, "account", accounts.get_value())}
                    {text_with("Paid on", form, "day", "date", "", Signal::derive(|| false))}
                })}
                {move || (if new { later() } else { !paid }).then(|| text_with("Pay by (optional)", form, "due_day", "date", "", Signal::derive(|| false)))}
                {move || asks().then(|| view! { <p class="note warn">{format!("Above {} an administrator approves first. Choose To pay later.", rs(limit))}</p> })}
                {text("Note (optional)", form, "note")}
                <details>
                    <summary>"Bill number, date and GST"</summary>
                    {text("Bill number", form, "bill_no")}
                    {text_with("Date on the bill", form, "bill_day", "date", "", Signal::derive(|| false))}
                    {text("GST in the amount (rupees)", form, "gst_amount")}
                </details>
                <PhotoField file=file/>
            </div>
            <div class="sheet-foot">
                <button class="btn" on:click=move |_| on_close.run(())>"Cancel"</button>
                <button class="btn primary" disabled=move || busy.get() on:click=go>"Save"</button>
            </div>
        </Sheet>
    }
}

#[component]
fn See(setup: Setup, e: Expense, on_close: Callback<()>, done: Callback<()>) -> impl IntoView {
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let changing = RwSignal::new(false);
    // Asking why: "refuse" or "cancel".
    let why = RwSignal::new(None::<&'static str>);
    let file = RwSignal::new_local(None::<web_sys::File>);
    let from = sources(&setup);
    let form = RwSignal::new(json!({"account": from.first().map(|f| f.0.clone()), "day": today(), "reason": ""}));
    let id = StoredValue::new(e.id.clone());
    let own = ["manual", "recurring"].contains(&e.source.as_str());
    let open = e.status != "cancelled";
    let (tone, words) = state(&e);
    let paid_from = e.payment_account_id.as_ref().and_then(|a| setup.accounts.iter().find(|x| x.id == *a)).map(|a| a.name.clone());
    let paid_from = if e.cash_shift_id.is_some() { Some("A cash drawer".to_string()) } else { paid_from };
    let fact = |k: &'static str, v: Option<String>| {
        v.filter(|v| !v.is_empty()).map(|v| view! { <div class="li"><span class="grow muted">{k}</span><span>{v}</span></div> })
    };
    let approver = setup.approver;
    let may_cancel = own && open && (e.status != "paid" || approver);
    let (to_approve, to_pay, has_photo) = (e.status == "to_approve", e.status == "to_pay", e.document_id.is_some());
    let accounts = StoredValue::new(from);
    let both = StoredValue::new((setup, e.clone()));
    let look = move |_| {
        spawn_local(async move {
            match api::get::<Data<Value>>(&format!("/expenses/{}/photo", id.get_value())).await {
                Ok(d) => api::open(d.data["url"].as_str().unwrap_or_default()),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let answer = move |_| {
        let reason = get_str(form, "reason");
        let (path, body) = match why.get_untracked() {
            Some("refuse") => ("decide", json!({"yes": false, "reason": reason})),
            _ => ("cancel", json!({"reason": reason})),
        };
        save(format!("/expenses/{}/{path}", id.get_value()), body, busy, error, move |_| done.run(()));
    };
    view! {
        {move || changing.get().then(|| {
            let (setup, e) = both.get_value();
            view! { <Form setup=setup old=Some(e) on_close=Callback::new(move |()| changing.set(false)) done=done/> }
        })}
        <Sheet title=e.paid_to.clone().unwrap_or_else(|| e.category.clone()) on_close=on_close>
            <div class="sheet-body">
                <ErrorNote error=error/>
                <div class="spread"><b class="amount">{rs(e.amount)}</b><Badge tone=tone>{words}</Badge></div>
                <div class="panel"><div class="list">
                    {fact("What for", Some(e.category.clone()))}
                    {fact("Clinic", e.clinic_name.clone())}
                    {fact("GST in it", e.gst_amount.map(rs))}
                    {fact("Bill number", e.bill_no.clone())}
                    {fact("Date on the bill", e.bill_day.as_deref().map(day_text))}
                    {fact("Paid on", (e.status == "paid").then(|| day_text(&super::bills::day_of(e.spent_at))))}
                    {fact("Paid from", paid_from)}
                    {fact("Written by", e.by_name.clone())}
                    {fact("Note", e.note.clone())}
                    {fact("Why cancelled", e.cancel_reason.clone())}
                </div></div>
                {if has_photo { view! { <button class="btn" on:click=look>"Open the bill"</button> }.into_any() }
                 else if own && open { view! {
                    <PhotoField file=file/>
                    {move || file.with(|f| f.is_some()).then(|| view! { <button class="btn" disabled=move || busy.get()
                        on:click=move |_| if let Some(f) = file.get_untracked() { send_photo(id.get_value(), f, busy, error, done) }>"Save the photo"</button> })}
                 }.into_any() } else { ().into_any() }}
                {move || (to_pay && why.get().is_none()).then(|| view! {
                    {select("Pay from", form, "account", accounts.get_value())}
                    {text_with("Paid on", form, "day", "date", "", Signal::derive(|| false))}
                })}
                {move || why.get().map(|w| text(if w == "refuse" { "Why not?" } else { "Why cancel it?" }, form, "reason"))}
            </div>
            <div class="sheet-foot">
                {move || if why.get().is_some() {
                    view! {
                        <button class="btn" on:click=move |_| why.set(None)>"Back"</button>
                        <button class="btn danger" disabled=move || busy.get() on:click=answer>{if why.get() == Some("refuse") { "Do not approve" } else { "Cancel this expense" }}</button>
                    }.into_any()
                } else {
                    view! {
                        {may_cancel.then(|| view! { <button class="btn" on:click=move |_| why.set(Some("cancel"))>"Cancel expense"</button> })}
                        {(own && open).then(|| view! { <button class="btn" on:click=move |_| changing.set(true)>"Change"</button> })}
                        {(to_approve && approver).then(|| view! {
                            <button class="btn" on:click=move |_| why.set(Some("refuse"))>"Not approved"</button>
                            <button class="btn primary" disabled=move || busy.get()
                                on:click=move |_| save(format!("/expenses/{}/decide", id.get_value()), json!({"yes": true}), busy, error, move |_| done.run(()))>"Approve"</button>
                        })}
                        {to_pay.then(|| view! { <button class="btn primary" disabled=move || busy.get()
                            on:click=move |_| save(format!("/expenses/{}/pay", id.get_value()), json!({"account": get_str(form, "account"), "day": get_str(form, "day")}), busy, error, move |_| done.run(()))>"Mark paid"</button> })}
                    }.into_any()
                }}
            </div>
        </Sheet>
    }
}

#[component]
fn MonthlyBills(setup: Setup) -> impl IntoView {
    let list = RwSignal::new(None::<Vec<Monthly>>);
    let error = RwSignal::new(None::<String>);
    let open = RwSignal::new(None::<Option<Monthly>>);
    let load = move || get("/expenses/monthly".into(), list, error);
    Effect::new(move |_| load());
    let many = setup.clinics.len() > 1;
    let setup = StoredValue::new(setup);
    view! {
        <ErrorNote error=error/>
        <div class="panel">
            <div class="section spread">
                <p class="muted">"Rent, internet, yearly contracts: a bill to pay is made each month."</p>
                <button class="btn primary" on:click=move |_| open.set(Some(None))>"Add monthly bill"</button>
            </div>
            {move || match list.get() {
                None => loading(),
                Some(v) if v.is_empty() => view! { <Empty title="No monthly bills" hint="Add the rent, and it is on the list every month."/> }.into_any(),
                Some(v) => view! { <div class="list">{v.into_iter().map(|m| {
                    let edit = m.clone();
                    let more = [m.paid_to.clone(), many.then(|| m.clinic_name.clone()).flatten(), Some(format!("pay by day {}", m.due_date)), m.note.clone()]
                        .into_iter().flatten().collect::<Vec<_>>().join(", ");
                    view! {
                        <button class="li" on:click=move |_| open.set(Some(Some(edit.clone())))>
                            <span class="grow"><strong>{m.category}</strong><div class="sub">{more}</div></span>
                            <span class="right"><b class="mono">{rs(m.amount)}</b>{(m.is_active == 0).then(|| view! { <Badge tone="muted">"Stopped"</Badge> })}</span>
                        </button>
                    }
                }).collect_view()}</div> }.into_any(),
            }}
        </div>
        {move || open.get().map(|m| view! {
            <MonthlySheet setup=setup.get_value() old=m on_close=Callback::new(move |()| open.set(None)) done=Callback::new(move |()| { open.set(None); load(); })/>
        })}
    }
}

#[component]
fn MonthlySheet(setup: Setup, old: Option<Monthly>, on_close: Callback<()>, done: Callback<()>) -> impl IntoView {
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let new = old.is_none();
    let mut kinds = same(&setup.categories);
    if let Some(m) = &old
        && !setup.categories.contains(&m.category)
    {
        kinds.push((m.category.clone(), m.category.clone()));
    }
    let clinic = setup.clinic.clone().filter(|c| setup.clinics.iter().any(|x| x.id == *c)).or_else(|| setup.clinics.first().map(|c| c.id.clone()));
    let form = RwSignal::new(match old {
        Some(m) => {
            json!({"id": m.id, "clinic_id": m.clinic_id, "category": m.category, "paid_to": m.paid_to, "amount": plain(m.amount), "gst_amount": m.gst_amount.map(plain),
            "note": m.note, "due_date": m.due_date.to_string(), "is_active": m.is_active == 1})
        }
        None => {
            json!({"clinic_id": clinic, "category": setup.categories.first(), "paid_to": "", "amount": "", "gst_amount": "", "note": "", "due_date": "5", "is_active": true})
        }
    });
    let go = move |_| {
        let mut body: Value = form.get_untracked();
        if paise(&mut body, "amount").is_err() || body["amount"].is_null() || paise(&mut body, "gst_amount").is_err() {
            error.set(Some("Give the amount".into()));
            return;
        }
        body["due_date"] = json!(body["due_date"].as_str().and_then(|d| d.parse::<i64>().ok()).unwrap_or(0));
        save("/expenses/monthly".into(), body, busy, error, move |_| done.run(()));
    };
    let days: Vec<(String, String)> = (1..=28).map(|d| (d.to_string(), d.to_string())).collect();
    view! {
        <Sheet title=if new { "Add monthly bill" } else { "Change monthly bill" } on_close=on_close>
            <div class="sheet-body">
                <ErrorNote error=error/>
                {(setup.clinics.len() > 1).then(|| select("Clinic", form, "clinic_id", pairs(&setup.clinics)))}
                {select("What for", form, "category", kinds)}
                {text("Amount in rupees", form, "amount")}
                {text("GST in the amount (optional)", form, "gst_amount")}
                {text("Paid to (optional)", form, "paid_to")}
                {select("Pay by this day of the month", form, "due_date", days)}
                {text("Note (optional)", form, "note")}
                {(!new).then(|| tick("Make this bill every month", form, "is_active"))}
                <p class="muted small">{if new { "The first bill is for this month." } else { "Bills already made stay as they are." }}</p>
            </div>
            <div class="sheet-foot"><button class="btn primary" disabled=move || busy.get() on:click=go>"Save"</button></div>
        </Sheet>
    }
}

#[component]
fn Rules(setup: Setup, changed: Callback<()>) -> impl IntoView {
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let saved = RwSignal::new(false);
    let form = RwSignal::new(json!({
        "above": if setup.approve_above == 0 { String::new() } else { plain(setup.approve_above) }, "categories": setup.categories.join("\n"),
    }));
    let go = move |_| {
        let mut body: Value = form.get_untracked();
        if paise(&mut body, "above").is_err() {
            error.set(Some("Give the amount in rupees, or leave it empty".into()));
            return;
        }
        let list: Vec<&str> = body["categories"].as_str().unwrap_or("").lines().collect();
        let send = json!({"approve_above": body["above"].as_i64().unwrap_or(0), "categories": list});
        saved.set(false);
        save("/expenses/settings".into(), send, busy, error, move |_| {
            saved.set(true);
            changed.run(());
        });
    };
    view! {
        <div class="panel section">
            <ErrorNote error=error/>
            {move || saved.get().then(|| view! { <p class="note-ok">"Saved"</p> })}
            {text_with("An administrator approves expenses above (rupees)", form, "above", "text", "Leave it empty if nobody needs to approve.", Signal::derive(|| false))}
            <div class="field"><label for="ex-cats">"Categories, one on each line"</label>
                <textarea id="ex-cats" class="input" rows="16" prop:value=move || get_str(form, "categories") on:input=move |ev| form.update(|f| f["categories"] = json!(event_target_value(&ev)))></textarea>
                <span class="hint">"What was written before keeps its category."</span></div>
            <div class="row-end"><button class="btn primary" disabled=move || busy.get() on:click=go>"Save"</button></div>
        </div>
    }
}

/// On an account's statement: money taken out by hand becomes an expense with a category.
#[component]
pub(crate) fn FromMove(move_id: String, on_close: Callback<()>, done: Callback<()>) -> impl IntoView {
    let setup = RwSignal::new(None::<Setup>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let form = RwSignal::new(json!({"move_id": move_id}));
    get("/expenses/setup".into(), setup, error);
    Effect::new(move |_| {
        if let Some(s) = setup.get() {
            form.update(|f| {
                f["category"] = json!(s.categories.first());
                f["clinic_id"] = json!(s.clinic.or_else(|| s.clinics.first().map(|c| c.id.clone())));
            });
        }
    });
    view! {
        <Sheet title="Make it an expense" on_close=on_close>
            <div class="sheet-body">
                <ErrorNote error=error/>
                <p class="muted">"The same money, with a category, so it shows in Expenses and in the profit of the clinic. The balance stays the same."</p>
                {move || setup.get().map(|s| view! {
                    {select("What for", form, "category", same(&s.categories))}
                    {select("Clinic", form, "clinic_id", pairs(&s.clinics))}
                })}
            </div>
            <div class="sheet-foot"><button class="btn primary" disabled=move || busy.get() || setup.with(|s| s.is_none())
                on:click=move |_| save("/expenses/from-move".into(), form.get_untracked(), busy, error, move |_| done.run(()))>"Save"</button></div>
        </Sheet>
    }
}
