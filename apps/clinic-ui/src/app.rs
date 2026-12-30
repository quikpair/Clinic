use crate::api;
use crate::model::{Notification, Session};
use crate::pages;
use crate::util::{ago, today_text};
use clinicflow_ui_kit::{CSS, Empty, Icon, Logo, initials};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::json;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Today,
    Queue,
    Vitals,
    Consult,
    Lab,
    Scans,
    Bookings,
    Patients,
    Billing,
    Bills,
    Drawer,
    Payouts,
    Expenses,
    Reports,
    Pharmacy,
    Stock,
    WhatsApp,
    TimeOff,
    Tasks,
    Attendance,
    Staff,
    Settings,
    /// One's own account: opened from the name, not in the menu.
    Account,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Page::Today => "Today",
            Page::Queue => "Queue",
            Page::Vitals => "Vitals",
            Page::Consult => "Consult",
            Page::Lab => "Lab",
            Page::Scans => "Scans",
            Page::Bookings => "Bookings",
            Page::Patients => "Patients",
            Page::TimeOff => "Time off",
            Page::Tasks => "Tasks",
            Page::Attendance => "Attendance",
            Page::Staff => "Staff",
            Page::Billing => "Billing",
            Page::Bills => "Bills",
            Page::Drawer => "Drawer",
            Page::Payouts => "Payouts",
            Page::Expenses => "Expenses",
            Page::Reports => "Reports",
            Page::Pharmacy => "Pharmacy",
            Page::Stock => "Stock",
            Page::WhatsApp => "WhatsApp",
            Page::Settings => "Settings",
            Page::Account => "My account",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Page::Today => "today",
            Page::Queue => "queue",
            Page::Vitals => "pulse",
            Page::Consult => "overview",
            Page::Lab => "lab",
            Page::Scans => "scan",
            Page::Bookings => "calendar",
            Page::Patients => "patients",
            Page::TimeOff => "calendar",
            Page::Tasks => "tasks",
            Page::Attendance => "activity",
            Page::Staff => "user",
            Page::Billing => "billing",
            Page::Bills => "receipt",
            Page::Drawer => "cash",
            Page::Payouts => "payout",
            Page::Expenses => "receipt",
            Page::Reports => "chart",
            Page::Pharmacy => "pharmacy",
            Page::Stock => "stock",
            Page::WhatsApp => "whatsapp",
            Page::Settings => "settings",
            Page::Account => "user",
        }
    }
}

/// The menu, in the order of the day: the desk, the money, the departments, then the office.
const GROUPS: [(&str, &[Page]); 4] = [
    ("Front desk", &[Page::Today, Page::Queue, Page::Vitals, Page::Consult, Page::Bookings, Page::Patients]),
    ("Money", &[Page::Billing, Page::Bills, Page::Drawer, Page::Payouts, Page::Expenses]),
    ("Departments", &[Page::Lab, Page::Scans, Page::Pharmacy, Page::Stock]),
    ("Office", &[Page::Attendance, Page::Staff, Page::Reports, Page::WhatsApp, Page::Tasks, Page::TimeOff, Page::Settings]),
];

/// Pages this person may open (role and the clinic's plan).
pub fn pages_for(s: &Session) -> Vec<Page> {
    let mut v = Vec::new();
    if s.is(&["receptionist", "booking_operator", "nurse", "doctor"]) {
        v.push(Page::Today);
    }
    if s.has("reception") && s.is(&["receptionist", "nurse", "doctor", "tv_manager"]) {
        v.push(Page::Queue);
    }
    if s.has("reception") && s.is(&["nurse"]) {
        v.push(Page::Vitals);
    }
    // The consultation is for doctors (their login linked to a doctor), not for admins as such.
    if s.has("reception") && (s.user.role == "doctor" || s.user.roles.iter().any(|r| r == "doctor")) {
        v.push(Page::Consult);
    }
    if s.has("booking") && (s.is(&["receptionist", "booking_operator"]) || s.is_admin()) {
        v.push(Page::Bookings);
    }
    if s.is(&["receptionist", "booking_operator", "nurse", "doctor"]) {
        v.push(Page::Patients);
    }
    if s.has("billing") && s.is(&["receptionist", "billing_staff", "accountant"]) {
        v.push(Page::Billing);
    }
    if s.has("billing") && s.is(&["billing_staff", "accountant"]) {
        v.push(Page::Bills);
    }
    if s.has("billing") && s.is(&["accountant"]) {
        v.push(Page::Payouts);
    }
    if s.has("expenses") && (s.can("expenses.create") || s.can("expenses.approve")) {
        v.push(Page::Expenses);
    }
    if s.has("laboratory") && s.is(&["lab_technician", "lab_manager"]) {
        v.push(Page::Lab);
    }
    if s.has("radiology") && s.is(&["radiology_technician", "radiologist"]) {
        v.push(Page::Scans);
    }
    if s.has("pharmacy") && s.is(&["pharmacist", "pharmacy_manager"]) {
        v.push(Page::Pharmacy);
    }
    if s.has("pharmacy") && s.is(&["pharmacist", "pharmacy_manager", "purchase_officer", "inventory_manager", "warehouse_manager"]) {
        v.push(Page::Stock);
    }
    // Everyone who takes cash keeps a drawer.
    if s.is(&["receptionist", "billing_staff", "accountant", "pharmacist", "pharmacy_manager", "lab_manager", "radiologist"]) {
        v.push(Page::Drawer);
    }
    if !s.reports().is_empty() {
        v.push(Page::Reports);
    }
    if s.has("whatsapp") && s.is(&["receptionist", "booking_operator"]) {
        v.push(Page::WhatsApp);
    }
    // Doctors ask for their own time off (shown only once their login is linked to a doctor).
    if s.user.role == "doctor" || s.user.roles.iter().any(|r| r == "doctor") {
        v.push(Page::TimeOff);
    }
    if s.has("hrm") {
        v.push(Page::Attendance);
        if ["hrm.attendance", "hrm.leave", "hrm.staff", "hrm.payroll"].iter().any(|p| s.can(p)) {
            v.push(Page::Staff);
        }
    }
    v.push(Page::Tasks);
    if s.is_admin() {
        v.push(Page::Settings);
    }
    v
}

/// The name staff see for a role key.
fn role_label(key: &str) -> &'static str {
    clinicflow_domain::roles::Role::parse(key).map(|r| r.label()).unwrap_or("Staff")
}

/// Signed-in state shared by every page.
#[derive(Clone, Copy)]
pub struct Ctx {
    pub session: RwSignal<Option<Session>>,
}

/// Moving between pages from inside one: the page shown, and the visit open on Consult.
#[derive(Clone, Copy)]
pub struct Nav {
    pub page: RwSignal<Page>,
    pub consult: RwSignal<Option<String>>,
    /// A patient to open on Patients.
    pub patient: RwSignal<Option<String>>,
}

impl Ctx {
    /// Call when the API says the sign-in ended.
    pub fn check(&self, err: &str) {
        if err == api::SIGNED_OUT {
            api::set_token(None);
            self.session.set(None);
        }
    }
}

/// The tab super admin opens to help a company: the code after the # signs it in once.
#[component]
pub fn HelpApp() -> impl IntoView {
    let session = RwSignal::new(None::<Session>);
    provide_context(Ctx { session });
    let said = RwSignal::new("Opening…".to_owned());
    let code = web_sys::window().and_then(|w| w.location().hash().ok()).unwrap_or_default().trim_start_matches('#').to_owned();
    if let Some(h) = web_sys::window().and_then(|w| w.history().ok()) {
        let _ = h.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/help"));
    }
    spawn_local(async move {
        // The code works once; after a refresh the tab still has its own sign-in.
        let again = code.is_empty() && api::resume();
        let opened = if again { api::get::<Session>("/me").await } else { api::post::<Session>("/auth/help", json!({"code": code})).await };
        match opened {
            Ok(s) => {
                if !again {
                    api::set_token(Some(s.token.clone()));
                }
                said.set("You have left the company. You can close this tab.".into());
                session.set(Some(s));
            }
            Err(e) => said.set(e),
        }
    });
    view! {
        <style>{CSS}</style>
        <div class="app">
            {move || match session.get() {
                None => view! { <div class="signin"><div class="signin-form"><p role="status">{said}</p></div></div> }.into_any(),
                Some(s) => view! { <Shell session=s/> }.into_any(),
            }}
        </div>
    }
}

#[component]
pub fn App() -> impl IntoView {
    let session = RwSignal::new(None::<Session>);
    provide_context(Ctx { session });
    let resuming = RwSignal::new(api::resume());
    view! {
        <style>{CSS}</style>
        <div class="app">
            {move || match session.get() {
                None if resuming.get() => view! { <Resume path="/me" resuming=resuming signed_in=session/> }.into_any(),
                None => view! { <pages::login::Login/> }.into_any(),
                Some(s) => view! { <Shell session=s/> }.into_any(),
            }}
        </div>
    }
}

/// After a refresh: ask who this tab is signed in as. Only an ended sign-in goes to the sign-in page; with no
/// connection the tab keeps its sign-in and offers to try again.
#[component]
pub fn Resume<T>(path: &'static str, resuming: RwSignal<bool>, signed_in: RwSignal<Option<T>>) -> impl IntoView
where
    T: serde::de::DeserializeOwned + Clone + Send + Sync + 'static,
{
    let error = RwSignal::new(None::<String>);
    let ask = move || {
        error.set(None);
        spawn_local(async move {
            match api::get::<T>(path).await {
                Ok(v) => {
                    signed_in.set(Some(v));
                    resuming.set(false);
                }
                Err(e) if e == api::SIGNED_OUT => {
                    api::set_token(None);
                    resuming.set(false);
                }
                Err(e) => error.set(Some(e)),
            }
        })
    };
    ask();
    view! {
        <div class="resume">
            {move || match error.get() {
                None => view! { <p class="muted" role="status">"Opening ClinicFlow…"</p> }.into_any(),
                Some(e) => view! {
                    <div class="empty" role="alert">
                        <p class="empty-title">"Could not open ClinicFlow"</p>
                        <p class="muted">{e}</p>
                    </div>
                    <button class="btn primary" on:click=move |_| ask()>"Try again"</button>
                }.into_any(),
            }}
        </div>
    }
}

#[derive(Deserialize)]
struct NotifList {
    data: Vec<Notification>,
    unread: usize,
}

#[component]
fn Shell(session: Session) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let allowed = pages_for(&session);
    let first = allowed.first().copied().unwrap_or(Page::Today);
    let last = api::last_page().and_then(|l| allowed.iter().copied().chain([Page::Account]).find(|p| p.label() == l));
    let page = RwSignal::new(last.unwrap_or(first));
    Effect::new(move |_| api::keep_page(page.get().label()));
    provide_context(Nav { page, consult: RwSignal::new(None), patient: RwSignal::new(None) });
    let notes = RwSignal::new(Vec::<Notification>::new());
    let unread = RwSignal::new(0usize);
    let bell_open = RwSignal::new(false);

    let load_notes = move || {
        spawn_local(async move {
            match api::get::<NotifList>("/notifications").await {
                Ok(n) => {
                    notes.set(n.data);
                    unread.set(n.unread);
                }
                Err(e) => ctx.check(&e),
            }
        })
    };
    load_notes();
    spawn_local(crate::pages::my_notifications::renew(session.user.id.clone()));
    // Hand-overs (doctor finished, pay first, WhatsApp chat waiting) show up at once.
    crate::live::listen(false);
    crate::live::refresh(&["app_notifications"], 60, load_notes);

    // How many of my tasks are due, beside Tasks in the menu.
    let due = RwSignal::new(0_i64);
    let load_due = move || {
        spawn_local(async move {
            if let Ok(d) = api::get::<api::Data<i64>>("/tasks/due").await {
                due.set(d.data);
            }
        })
    };
    load_due();
    crate::live::refresh(&["tasks"], 300, load_due);

    let signed_helper = session.user.helper.is_some();
    // My check-in, and for a manager how many days wait: both beside the menu.
    let mine = RwSignal::new(None::<pages::attendance::Mine>);
    let waiting = RwSignal::new(0_i64);
    if allowed.contains(&Page::Attendance) {
        pages::attendance::watch(mine);
    }
    if allowed.contains(&Page::Staff) {
        // Attendance to review, and leave to answer.
        let ask = StoredValue::new(
            [("hrm.attendance", "/staff-attendance/waiting"), ("hrm.leave", "/staff-leave/waiting")]
                .into_iter()
                .filter(|(p, _)| session.can(p))
                .map(|(_, u)| u)
                .collect::<Vec<_>>(),
        );
        let load = move || {
            spawn_local(async move {
                let mut n = 0;
                for url in ask.get_value() {
                    match api::get::<api::Data<i64>>(url).await {
                        Ok(d) => n += d.data,
                        Err(_) => return,
                    }
                }
                waiting.set(n);
            })
        };
        load();
        crate::live::refresh(&["attendance_punches", "attendance_requests", "leave_requests"], 300, load);
    }

    // On a clinic PC that is not in step with ClinicFlow online: everybody sees it, not only the admin.
    let notice = RwSignal::new(None::<String>);
    if !signed_helper {
        let load = move || {
            spawn_local(async move {
                if let Ok(v) = api::get::<serde_json::Value>("/sync/notice").await {
                    notice.set(v["notice"].as_str().map(String::from));
                }
            })
        };
        load();
        crate::live::refresh(&[], 300, load);
    }

    let leave = Callback::new(move |()| {
        spawn_local(async move {
            let _ = api::post::<serde_json::Value>("/auth/logout", json!({})).await;
            api::set_token(None);
            ctx.session.set(None);
        })
    });
    let leaving = RwSignal::new(None::<i64>);
    let helping = session.user.helper.is_some();
    let sign_out = move |_| match mine.with_untracked(|m| m.as_ref().and_then(|m| m.open.as_ref().map(|o| o.start))) {
        Some(since) if !helping => leaving.set(Some(since)),
        _ => leave.run(()),
    };

    // The browser tells us when the network drops; staff see it before a save fails.
    let now_online = || {
        let nav = js_sys::Reflect::get(&js_sys::global(), &"navigator".into()).ok();
        nav.and_then(|n| js_sys::Reflect::get(&n, &"onLine".into()).ok()).and_then(|v| v.as_bool()).unwrap_or(true)
    };
    let online = RwSignal::new(now_online());
    let on = window_event_listener(leptos::ev::online, move |_| online.set(true));
    let off = window_event_listener(leptos::ev::offline, move |_| online.set(false));
    on_cleanup(move || {
        on.remove();
        off.remove();
    });
    let conn = move || if online.get() { "Online" } else { "No connection" };

    // Notifications open as a real dialog: focus stays inside it and Esc closes it.
    let drop = NodeRef::<leptos::html::Dialog>::new();
    Effect::new(move |_| {
        if bell_open.get()
            && let Some(d) = drop.get()
        {
            let _ = d.show_modal();
        }
    });

    // Phone: every page that does not fit at the bottom, as a full-screen list.
    let more = RwSignal::new(false);
    // Doctors see Attendance only where they check in too.
    let only_doctor = session.user.role == "doctor" && session.user.roles.iter().all(|r| r == "doctor");
    let item = move |p: Page| {
        let gone = move || p == Page::Attendance && !mine.with(|m| m.as_ref().map(|m| m.applies).unwrap_or(!only_doctor));
        view! {
            <button class="nav" hidden=gone class:on=move || page.get() == p on:click=move |_| { more.set(false); page.set(p); } aria-current=move || (page.get() == p).then_some("page")>
                <Icon name=p.icon()/>
                <span>{p.label()}</span>
                {move || (p == Page::Tasks && due.get() > 0).then(|| view! { <span class="dot" aria-label=format!("{} due", due.get())>{due.get()}</span> })}
                {move || (p == Page::Staff && waiting.get() > 0).then(|| view! { <span class="dot" aria-label=format!("{} to review", waiting.get())>{waiting.get()}</span> })}
            </button>
        }
    };
    let few = allowed.len() <= 5;
    let menu = {
        let allowed = allowed.clone();
        move || {
            GROUPS
                .iter()
                .filter_map(|(name, pages)| {
                    let mine: Vec<Page> = pages.iter().copied().filter(|p| allowed.contains(p)).collect();
                    (!mine.is_empty()).then(|| {
                        view! {
                            <div class="nav-group">
                                {(!few).then(|| view! { <p class="nav-head">{*name}</p> })}
                                {mine.into_iter().map(item).collect_view()}
                            </div>
                        }
                    })
                })
                .collect_view()
        }
    };
    let mut bottom: Vec<Page> = allowed.iter().copied().take(if few { 5 } else { 4 }).collect();
    // Everyone checks in on their phone: one tap away.
    if !few && !only_doctor && allowed.contains(&Page::Attendance) && !bottom.contains(&Page::Attendance) {
        bottom[3] = Page::Attendance;
    }
    let on_bottom = bottom.clone();
    let menu2 = menu.clone();

    let who = format!("{} ({})", session.user.name, role_label(&session.user.role));
    let short = initials(&session.user.name);
    let clinic = session.clinic.name.clone();
    let help = session.user.helper.is_some().then(|| (session.user.name.clone(), session.user.read_only));
    let is_admin = session.is_admin();
    // Doctors (not also at the desk) see their own queue with Start consultation.
    let doctor_view = session.user.roles.iter().chain(std::iter::once(&session.user.role)).any(|r| r == "doctor")
        && !session.is_admin()
        && !session.is(&["receptionist", "nurse"]);
    let company_admin = session.user.roles.iter().chain(std::iter::once(&session.user.role)).any(|r| r == "company_admin");
    view! {
        <div class="shell">
            <nav class="rail" aria-label="Main">
                <div class="rail-brand"><Logo/><span>"ClinicFlow"</span></div>
                <div class="rail-list">{menu()}</div>
                <div class="rail-end">
                    <button class="me" title=who aria-label="My account" on:click=move |_| page.set(Page::Account)>
                        <span class="avatar">{short}</span>
                        <span class="me-who"><b class="clip">{session.user.name.clone()}</b><span class="clip">{role_label(&session.user.role)}</span></span>
                    </button>
                    <button class="nav" on:click=sign_out>
                        <Icon name="logout"/>
                        <span>"Sign out"</span>
                    </button>
                </div>
            </nav>
            <header class="top">
                <div class="top-title">
                    <h1>{move || page.get().label()}</h1>
                    <div class="top-sub"><span class="clip">{clinic}</span><span>{today_text()}</span></div>
                </div>
                <span class="conn" class:off=move || !online.get() role="status">{conn}</span>
                <div class="bell">
                    <button class="btn icon" aria-label=move || format!("Notifications, {} unread", unread.get()) aria-expanded=move || bell_open.get().to_string() on:click=move |_| bell_open.update(|o| *o = !*o)>
                        <Icon name="bell"/>
                    </button>
                    {move || (unread.get() > 0).then(|| view! { <span class="dot">{unread.get()}</span> })}
                    <Show when=move || bell_open.get()>
                        <dialog
                            class="drop"
                            node_ref=drop
                            aria-label="Notifications"
                            on:close=move |_| bell_open.set(false)
                            on:click=move |ev| {
                                // A click on the dialog itself is a click outside the list (its backdrop).
                                if event_target::<web_sys::Element>(&ev).tag_name() == "DIALOG" {
                                    bell_open.set(false);
                                }
                            }
                        >
                            <div class="drop-head">"Notifications"</div>
                            {move || {
                                let list = notes.get();
                                if list.is_empty() {
                                    view! { <Empty title="No notifications" hint="Hand-overs from the doctor, pharmacy and WhatsApp show here."/> }.into_any()
                                } else {
                                    list.into_iter()
                                        .map(|n| {
                                            let id = n.id.clone();
                                            view! {
                                                <button class="item" class:unread=n.read_at.is_none() on:click=move |_| {
                                                    let id = id.clone();
                                                    spawn_local(async move {
                                                        let _ = api::post::<serde_json::Value>(&format!("/notifications/{id}/read"), json!({})).await;
                                                        load_notes();
                                                    });
                                                }>
                                                    <div class="spread"><strong>{n.title.clone()}</strong><span class="muted small">{ago(n.created_at)}</span></div>
                                                    <div class="muted">{n.body.clone()}</div>
                                                </button>
                                            }
                                        })
                                        .collect_view()
                                        .into_any()
                                }
                            }}
                        </dialog>
                    </Show>
                </div>
                <button class="btn icon signout" aria-label="My account" on:click=move |_| page.set(Page::Account)><Icon name="user"/></button>
                <button class="btn icon signout" aria-label="Sign out" on:click=sign_out><Icon name="logout"/></button>
            </header>
            <main class="content">
                {help.map(|(name, look)| view! {
                    <div class="helping" role="status"><span>{format!("ClinicFlow team, as {name}. {}", if look { "You can look but not change anything." } else { "What you change is real." })}</span>
                        <button class="btn small" on:click=sign_out>"Leave"</button></div>
                })}
                {move || notice.get().map(|n| view! { <p class="note warn" role="status">{n}</p> })}
                {(!helping).then(|| view! { <pages::attendance::AttendanceStrip mine=mine/> })}
                {move || match page.get() {
                    Page::Today => view! { <pages::today::Today/> }.into_any(),
                    Page::Queue => view! { <pages::queue::Queue doctor_view=doctor_view/> }.into_any(),
                    Page::Vitals => view! { <pages::vitals::Vitals/> }.into_any(),
                    Page::Consult => view! { <pages::consult::Consult/> }.into_any(),
                    Page::Lab => view! { <pages::lab::Lab/> }.into_any(),
                    Page::Scans => view! { <pages::scans::Scans/> }.into_any(),
                    Page::Bookings => view! { <pages::bookings::Bookings/> }.into_any(),
                    Page::Patients => view! { <pages::patients::Patients/> }.into_any(),
                    Page::Attendance => view! { <pages::attendance::Attendance/> }.into_any(),
                    Page::Staff => view! { <pages::staff::Staff/> }.into_any(),
                    Page::Tasks => view! { <pages::tasks::Tasks/> }.into_any(),
                    Page::TimeOff => view! { <pages::doctors::MyTimeOff/> }.into_any(),
                    Page::Billing => view! { <pages::billing::Billing/> }.into_any(),
                    Page::Bills => view! { <pages::bills::BillsPage/> }.into_any(),
                    Page::Drawer => view! { <pages::drawer::DrawerPage/> }.into_any(),
                    Page::Expenses => view! { <pages::expenses::ExpensesPage/> }.into_any(),
                    Page::Payouts => view! { <pages::payouts::PayoutsPage/> }.into_any(),
                    Page::Reports => view! { <pages::reports::ReportsPage/> }.into_any(),
                    Page::Pharmacy => view! { <pages::pharmacy::Pharmacy/> }.into_any(),
                    Page::Stock => view! { <pages::stock::Stock/> }.into_any(),
                    Page::WhatsApp => view! { <pages::whatsapp::WhatsApp is_admin=is_admin/> }.into_any(),
                    Page::Account => view! { <pages::account::Account/> }.into_any(),
                    Page::Settings => view! { <pages::settings::Settings company_admin=company_admin/> }.into_any(),
                }}
            </main>
            {move || leaving.get().map(|since| view! { <pages::attendance::SignOutSheet since=since sign_out=leave on_close=Callback::new(move |()| leaving.set(None))/> })}
            {move || more.get().then(|| view! { <nav class="more-menu" aria-label="All pages">{menu2()}</nav> })}
            <nav class="tabs-bottom" aria-label="Main">
                {bottom.into_iter().map(item).collect_view()}
                {(!few).then(|| view! {
                    <button class="nav" class:on=move || more.get() || !on_bottom.contains(&page.get()) aria-expanded=move || more.get().to_string() on:click=move |_| more.update(|m| *m = !*m)>
                        <Icon name="more"/>
                        <span>"More"</span>
                    </button>
                })}
            </nav>
        </div>
    }
}
