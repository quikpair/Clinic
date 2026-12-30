//! ClinicFlow staff app. Pure Rust (Leptos). Same build for the web (PWA) and inside the Tauri apps.

mod api;
mod app;
mod live;
mod model;
mod pages;
mod platform;
mod platform_deploy;
mod platform_ops;
mod platform_plans;
mod platform_storage;
mod portal;
mod portal_push;
mod public_booking;
mod screens;
mod shared_report;
mod signup;
mod util;

fn main() {
    console_error_panic_hook::set_once();
    // Super admin has its own app and navigation (doc 18).
    let path = web_sys::window().and_then(|w| w.location().pathname().ok()).unwrap_or_default();
    if path.starts_with("/book/") {
        // Patients' online booking: no sign-in.
        leptos::mount::mount_to_body(public_booking::PublicBooking);
    } else if path.starts_with("/p/") {
        // The patient portal: patients sign in with a phone code.
        leptos::mount::mount_to_body(portal::Portal);
    } else if path.starts_with("/r/") {
        // A lab report behind the link staff gave the patient.
        leptos::mount::mount_to_body(shared_report::SharedReport);
    } else if path == "/reset" {
        // The link in the "forgot password" email.
        leptos::mount::mount_to_body(pages::account::ResetPage);
    } else if path == "/connect" {
        // An AI assistant asks to act for a staff member.
        leptos::mount::mount_to_body(pages::assistants::ConnectApp);
    } else if path == "/tv" || path == "/kiosk" {
        // A paired waiting-room TV or check-in kiosk: no staff sign-in.
        let kind = if path == "/tv" { screens::Kind::Tv } else { screens::Kind::Kiosk };
        leptos::mount::mount_to_body(move || leptos::view! { <screens::Screen kind=kind/> });
    } else if path == "/platform" || path.starts_with("/platform/") {
        leptos::mount::mount_to_body(platform::PlatformApp);
    } else if path == "/help" {
        // Super admin › Company › Open to help.
        leptos::mount::mount_to_body(app::HelpApp);
    } else {
        leptos::mount::mount_to_body(app::App);
    }
    // The loading screen in index.html.
    if let Some(boot) = web_sys::window().and_then(|w| w.document()).and_then(|d| d.get_element_by_id("boot")) {
        boot.remove();
    }
}
