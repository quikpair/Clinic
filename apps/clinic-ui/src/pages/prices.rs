//! Settings › Services and prices (mock-up docs/mockups/prices-fees-activity.html, port step 9i).

use super::lists::rupees;
use super::settings::{Sheet, get_str, loading, opts, save, select, text, text_with, tick};
use super::stock::get;
use clinicflow_ui_kit::{Badge, Empty, ErrorNote, Icon, parse_rupees, rs};
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct ClinicPrice {
    clinic_id: String,
    price: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Item {
    id: String,
    name: String,
    category: String,
    price: i64,
    tax_rate: i64,
    hsn_sac: Option<String>,
    doctor_fee: bool,
    is_active: bool,
    fixed: bool,
    clinics: Vec<ClinicPrice>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Clinic {
    id: String,
    name: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct All {
    services: Vec<Item>,
    clinics: Vec<Clinic>,
}

#[component]
pub fn PricesPart(company_admin: bool) -> impl IntoView {
    let data = RwSignal::new(None::<All>);
    let error = RwSignal::new(None::<String>);
    let search = RwSignal::new(String::new());
    let open = RwSignal::new(None::<Option<Item>>);
    let load = move || get("/admin/prices".into(), data, error);
    load();
    let close = Callback::new(move |changed: bool| {
        set_timeout(move || open.set(None), std::time::Duration::ZERO);
        if changed {
            load();
        }
    });
    view! {
        <div class="panel">
            <div class="section spread">
                <input class="input set-search" type="search" placeholder="Search a service" aria-label="Search services"
                    prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev))/>
                {company_admin.then(|| view! { <button class="btn primary" on:click=move |_| open.set(Some(None))><Icon name="plus"/>"New service"</button> })}
            </div>
            <ErrorNote error=error/>
            {move || match data.get() {
                None => loading(),
                Some(d) => {
                    let find = search.get().trim().to_lowercase();
                    let shown: Vec<Item> = d.services.iter().filter(|s| s.name.to_lowercase().contains(&find)).cloned().collect();
                    if shown.is_empty() {
                        return view! { <Empty title="No service found" hint="Lab tests and scans have their own lists."/> }.into_any();
                    }
                    let clinics = d.clinics;
                    view! {
                        <div style="--cols:minmax(200px,2fr) minmax(120px,1fr) 80px minmax(140px,1.4fr) 110px 110px;--cols-m:minmax(180px,2fr) minmax(110px,1fr) 110px 110px">
                        <div class="thead" aria-hidden="true"><span>"Service"</span><span>"Kind"</span><span class="lg">"GST"</span><span class="lg">"Other prices"</span><span class="end">"Price"</span><span></span></div>
                        <div class="list">{shown.into_iter().map(|s| {
                            let gst = (s.tax_rate > 0).then(|| format!("{} %", s.tax_rate));
                            let mut own = Vec::new();
                            own.extend(s.clinics.iter().filter_map(|c| Some(format!("{} {}", clinics.iter().find(|x| x.id == c.clinic_id)?.name, rs(c.price?)))));
                            let s2 = s.clone();
                            view! {
                                <button class="li trow" on:click=move |_| open.set(Some(Some(s2.clone())))>
                                    <span class="grow"><strong>{s.name}</strong><div class="sub side">{s.category.clone()}</div></span>
                                    <span class="x">{s.category}</span>
                                    <span class="x lg num">{gst}</span>
                                    <span class="x lg">{own.join(", ")}</span>
                                    <span class="pair"><b class="num end">{rs(s.price)}</b>{(!s.is_active).then(|| view! { <Badge tone="plain">"Not in use"</Badge> })}</span>
                                </button>
                            }
                        }).collect_view()}</div></div>
                    }.into_any()
                }
            }}
        </div>
        {move || open.get().map(|s| view! { <PriceSheet item=s clinics=data.get_untracked().map(|d| d.clinics).unwrap_or_default() company_admin=company_admin on_close=close/> })}
    }
}

#[component]
fn PriceSheet(item: Option<Item>, clinics: Vec<Clinic>, company_admin: bool, on_close: Callback<bool>) -> impl IntoView {
    let form = RwSignal::new(match &item {
        Some(s) => {
            json!({"name": s.name, "category": s.category, "price": rupees(Some(s.price)), "tax": s.tax_rate.to_string(), "hsn": s.hsn_sac, "fee": s.doctor_fee, "active": s.is_active})
        }
        None => json!({"name": "", "category": "", "price": "", "tax": "0", "hsn": "", "fee": false, "active": true}),
    });
    let price_of = |c: &str| item.as_ref().and_then(|s| s.clinics.iter().find(|x| x.clinic_id == c)).and_then(|x| x.price);
    let own = StoredValue::new(clinics.iter().map(|c| (c.clone(), RwSignal::new(rupees(price_of(&c.id))))).collect::<Vec<_>>());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let title = item.as_ref().map(|s| s.name.clone()).unwrap_or_else(|| "New service".into());
    let can_stop = company_admin && item.as_ref().is_some_and(|s| !s.fixed);
    let path = item.as_ref().map(|s| format!("/admin/prices/{}", s.id)).unwrap_or_else(|| "/admin/prices".into());
    let many = clinics.len() > 1 || !company_admin;
    let keep = move |_| {
        let Some(price) = parse_rupees(&get_str(form, "price")) else {
            error.set(Some("Type the price in rupees".into()));
            return;
        };
        let mut rows = vec![];
        for (c, v) in own.get_value() {
            let t = v.get_untracked();
            let p = if t.trim().is_empty() { None } else { parse_rupees(&t) };
            if p.is_none() && !t.trim().is_empty() {
                error.set(Some(format!("Type the price at {} in rupees, or leave it empty", c.name)));
                return;
            }
            rows.push(json!({"clinic_id": c.id, "price": p}));
        }
        let f = form.get_untracked();
        let body = json!({
            "name": f["name"], "category": f["category"], "price": price, "tax_rate": get_str(form, "tax").parse::<i64>().unwrap_or(0),
            "hsn_sac": f["hsn"], "doctor_fee": f["fee"], "is_active": f["active"], "clinics": rows,
        });
        save(path.clone(), body, busy, error, move |_: Value| on_close.run(true));
    };
    view! {
        <Sheet title=title on_close=Callback::new(move |_| on_close.run(false))>
            <div class="sheet-body">
                {company_admin.then(|| view! {
                    <div>
                        {text("Name", form, "name")}
                        {text("Group", form, "category")}
                        {text("Price ₹", form, "price")}
                        {select("GST", form, "tax", opts(&[("0", "None"), ("5", "5 %"), ("12", "12 %"), ("18", "18 %"), ("28", "28 %")]))}
                        {text_with("HSN or SAC code", form, "hsn", "text", "Only if your accountant asks for it", Signal::derive(|| false))}
                        {tick("Counts for the doctor's share", form, "fee")}
                        {can_stop.then(|| tick("In use", form, "active"))}
                    </div>
                })}
                {many.then(|| view! {
                    <div>
                        <span class="label">"Another price at one clinic"</span>
                        {own.get_value().into_iter().map(|(c, v)| view! {
                            <label class="field"><span>{c.name}</span>
                                <input class="input" inputmode="decimal" placeholder=move || format!("Same, ₹{}", get_str(form, "price")) prop:value=move || v.get() on:input=move |ev| v.set(event_target_value(&ev))/>
                            </label>
                        }).collect_view()}
                    </div>
                })}
                <p class="muted small">"Bills already made keep their price."</p>
                <ErrorNote error=error/>
            </div>
            <div class="sheet-foot"><button class="btn primary" disabled=move || busy.get() on:click=keep>"Save"</button></div>
        </Sheet>
    }
}
