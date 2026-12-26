//! Settings for attendance (doc 13, mock-up docs/mockups/attendance.html): each clinic's place and radius, and the
//! company's rules.

use super::attendance::spot;
use super::settings::{get_str, load, loading, save, tick};
use clinicflow_domain::attendance::{Point, WORST_ACCURACY_M, distance_m, parse_point};
use clinicflow_ui_kit::{Badge, ErrorNote};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};

fn number(form: RwSignal<Value>, label: &'static str, key: &'static str) -> impl IntoView {
    let id = super::settings::next_id();
    view! {
        <label for=id.clone()>{label}</label>
        <input id=id class="input num" type="number" min="0" inputmode="numeric" prop:value=move || get_str(form, key)
            on:input=move |ev| form.update(|f| f[key] = event_target_value(&ev).parse::<i64>().map(|n| json!(n)).unwrap_or(Value::Null))/>
    }
}

#[component]
pub fn RulesPart() -> impl IntoView {
    let data = RwSignal::new(None::<Value>);
    let form = RwSignal::new(Value::Null);
    let (busy, error, saved) = (RwSignal::new(false), RwSignal::new(None::<String>), RwSignal::new(false));
    load("/admin/attendance-rules", data, error);
    Effect::new(move |_| {
        if let Some(d) = data.get() {
            form.set(d);
        }
    });
    let filled =
        move || ["late_after_min", "half_day_hours", "ask_after_min", "close_after_hours", "no_shift_hours"].iter().all(|k| form.with(|f| f[*k].is_i64()));
    view! {
        <div class="panel">
            {move || if data.with(Option::is_none) { if error.get().is_some() { view! { <div class="section"><ErrorNote error=error/></div> }.into_any() } else { loading() } } else { view! {
                <div class="section"><span class="section-title">"Late and half day"</span><div class="rules">
                    {number(form, "Late after (minutes)", "late_after_min")}
                    {number(form, "Half day under (hours)", "half_day_hours")}
                </div></div>
                <div class="section"><span class="section-title">"Forgotten check-out"</span><div class="rules">
                    {number(form, "Ask the person after shift end (minutes)", "ask_after_min")}
                    {number(form, "Check out by the system after shift end (hours)", "close_after_hours")}
                    {number(form, "With no shift, after check in (hours)", "no_shift_hours")}
                </div>
                <p class="muted small">"The time written is the shift end, and a manager reviews the day. With no shift, the manager fills in the time."</p></div>
                <div class="section">
                    {tick("Doctors check in too", form, "doctors")}
                    <p class="muted small">"Shifts, and who works when, are in Staff. Rules are the same for all clinics; days already worked do not change."</p>
                    <ErrorNote error=error/>
                    <div class="row-end">
                        {move || saved.get().then(|| view! { <span class="muted" role="status">"Saved"</span> })}
                        <button class="btn primary" disabled=move || busy.get() || !filled() on:click=move |_| {
                            saved.set(false);
                            save("/admin/attendance-rules".into(), form.get_untracked(), busy, error, move |_| saved.set(true));
                        }>"Save changes"</button>
                    </div>
                </div>
            }.into_any() }}
        </div>
    }
}

/// Where the phone was when Test here was pressed.
#[derive(Clone, Copy, PartialEq)]
struct Here {
    at: Point,
    accuracy: i64,
}

#[component]
pub fn PlacePanel(clinic_id: String) -> impl IntoView {
    let path = StoredValue::new(format!("/admin/clinics/{clinic_id}/attendance-place"));
    let form = RwSignal::new(Value::Null);
    let here = RwSignal::new(None::<Here>);
    let (busy, looking, saved) = (RwSignal::new(false), RwSignal::new(false), RwSignal::new(false));
    let error = RwSignal::new(None::<String>);
    let fill = move |d: Value| {
        let show = |v: &Value| v.as_f64().map(|n| format!("{n:.6}")).unwrap_or_default();
        form.set(json!({"on": d["on"], "lat": show(&d["lat"]), "lng": show(&d["lng"]), "radius_m": d["radius_m"]}));
    };
    let got = RwSignal::new(None::<Value>);
    super::stock::get(path.get_value(), got, error);
    Effect::new(move |_| {
        if let Some(d) = got.get() {
            fill(d);
        }
    });
    let place = Memo::new(move |_| parse_point(&format!("{},{}", get_str(form, "lat"), get_str(form, "lng"))));
    let radius = Memo::new(move |_| form.with(|f| f["radius_m"].as_i64().unwrap_or(100)));
    let look = move |set: bool| {
        looking.set(true);
        error.set(None);
        spawn_local(async move {
            let r = spot().await;
            if looking.try_get_untracked().is_none() {
                return;
            }
            looking.set(false);
            match r {
                Ok(s) => {
                    let Some(at) = Point::from_degrees(s.lat, s.lng) else { return };
                    if set {
                        saved.set(false);
                        form.update(|f| {
                            f["lat"] = json!(format!("{:.6}", s.lat));
                            f["lng"] = json!(format!("{:.6}", s.lng));
                        });
                    }
                    here.set(Some(Here { at, accuracy: s.accuracy.ceil() as i64 }));
                }
                Err(s) => error.set(Some(s.text())),
            }
        });
    };
    let field = move |label: &'static str, key: &'static str| {
        let id = super::settings::next_id();
        view! {
            <div class="field"><label for=id.clone()>{label}</label>
                <input id=id class="input num" inputmode="decimal" prop:value=move || get_str(form, key) on:input=move |ev| {
                    let v = event_target_value(&ev);
                    saved.set(false);
                    // Both together, as copied from Google Maps.
                    match parse_point(&v) {
                        Some(p) => form.update(|f| {
                            let (a, b) = p.degrees();
                            f["lat"] = json!(format!("{a:.6}"));
                            f["lng"] = json!(format!("{b:.6}"));
                        }),
                        None => form.update(|f| f[key] = json!(v)),
                    }
                }/></div>
        }
    };
    let result = move || {
        let (h, p) = (here.get()?, place.get()?);
        let d = distance_m(p, h.at);
        Some(if h.accuracy > WORST_ACCURACY_M {
            ("warn", format!("Only sure to within {} m. Try near a window.", h.accuracy))
        } else if d <= radius.get() {
            ("ok", format!("You are {d} m from the centre, inside"))
        } else {
            ("bad", format!("You are {d} m from the centre, outside"))
        })
    };
    // You, in the picture: north is up; outside the circle at the edge at most.
    let you = move || {
        let (h, p) = (here.get()?, place.get()?);
        let ((la, lo), (la2, lo2)) = (p.degrees(), h.at.degrees());
        let (up, right) = (la2 - la, (lo2 - lo) * la.to_radians().cos());
        let far = (distance_m(p, h.at) as f64 / radius.get().max(1) as f64 * 88.0).min(105.0);
        let len = up.hypot(right).max(1e-12);
        Some((140.0 + right / len * far, 112.0 - up / len * far))
    };
    let submit = move |_| {
        let f = form.get_untracked();
        let deg = |k: &str| -> Result<Option<f64>, ()> {
            let t = f[k].as_str().unwrap_or_default().trim().to_owned();
            if t.is_empty() { Ok(None) } else { t.parse().map(Some).map_err(|_| ()) }
        };
        let (Ok(lat), Ok(lng)) = (deg("lat"), deg("lng")) else {
            error.set(Some("Latitude and longitude are numbers, like 11.2588 and 75.7804".into()));
            return;
        };
        saved.set(false);
        let body = json!({"on": f["on"], "lat": lat, "lng": lng, "radius_m": f["radius_m"]});
        save(path.get_value(), body, busy, error, move |d| {
            fill(d);
            saved.set(true);
        });
    };
    view! {
        <div class="panel">
            {move || if form.with(Value::is_null) { if error.get().is_some() { view! { <div class="section"><ErrorNote error=error/></div> }.into_any() } else { loading() } } else { view! {
                <div class="section spread"><div><div class="section-title">"Attendance place"</div><div class="muted small">"Staff of this clinic can check in only inside the circle."</div></div>
                    {tick("Attendance on", form, "on")}</div>
                <div class="section"><div class="att-place">
                    <div class="att-form">
                        <div class="row"><button class="btn" disabled=move || looking.get() on:click=move |_| look(true)>{move || if looking.get() { "Finding where you are…" } else { "Use my current location" }}</button>
                            <span class="muted small">"Press this while standing in the clinic."</span></div>
                        <div><div class="inrow">{field("Latitude", "lat")}{field("Longitude", "lng")}</div>
                            <p class="muted small">"You can paste both together from Google Maps, like 11.2588, 75.7804."</p></div>
                        <div class="field"><label for="att-radius">{move || format!("Radius: {} m", radius.get())}</label>
                            <input id="att-radius" type="range" min="50" max="1000" step="10" prop:value=move || radius.get().to_string()
                                on:input=move |ev| { saved.set(false); if let Ok(n) = event_target_value(&ev).parse::<i64>() { form.update(|f| f["radius_m"] = json!(n)); } }/>
                            <span class="hint">{move || match radius.get() {
                                ..80 => "Small. Phones are often 10 to 30 m out, so some staff may be refused.",
                                301.. => "Large. People can check in from the road or nearby shops.",
                                _ => "Good for one building and its parking.",
                            }}</span></div>
                        <div class="row"><button class="btn" disabled=move || looking.get() || place.get().is_none() on:click=move |_| look(false)>"Test here"</button>
                            {move || result().map(|(tone, text)| view! { <Badge tone=tone>{text}</Badge> })}</div>
                    </div>
                    <div><svg class="ring" viewBox="0 0 280 240" role="img" aria-label="The radius around the clinic, and where you stand">
                            <circle cx="140" cy="112" r="88" fill="#E2F1E8" stroke="#2E7D57" stroke-width="2"/><rect x="133" y="105" width="14" height="14" rx="3" fill="#1B2430"/>
                            {move || you().map(|(x, y)| view! { <circle cx=x cy=y r="6" fill="#1767A8" stroke="#fff" stroke-width="2"/> })}
                            <text x="12" y="230" font-size="12" fill="#5D6B74">{move || if here.get().is_some() { "Black: clinic. Blue: you." } else { "Black: clinic." }}</text></svg>
                        {move || place.get().map(|p| { let (a, b) = p.degrees(); view! {
                            <a class="btn small ghost" href=format!("https://www.google.com/maps?q={a:.6},{b:.6}") target="_blank" rel="noopener">"Open in Google Maps"</a> } })}
                    </div>
                </div></div>
                <div class="section"><ErrorNote error=error/><div class="row-end">
                    {move || saved.get().then(|| view! { <span class="muted" role="status">"Saved"</span> })}
                    <button class="btn primary" disabled=move || busy.get() on:click=submit>"Save place"</button></div></div>
            }.into_any() }}
        </div>
    }
}
