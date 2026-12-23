//! ClinicFlow staff app. Pure Rust (Leptos). Same build for the web (PWA) and inside the Tauri apps.

mod api;
mod app;
mod model;
mod pages;
mod platform;
mod public_booking;
mod signup;
mod util;

fn main() {
    console_error_panic_hook::set_once();
    // Super admin has its own app and navigation (doc 18).
    let path = web_sys::window().and_then(|w| w.location().pathname().ok()).unwrap_or_default();
    if path.starts_with("/book/") {
        // Patients' online booking: no sign-in.
        leptos::mount::mount_to_body(public_booking::PublicBooking);
    } else if path == "/platform" || path.starts_with("/platform/") {
        leptos::mount::mount_to_body(platform::PlatformApp);
    } else {
        leptos::mount::mount_to_body(app::App);
    }
}
