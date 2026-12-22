//! ClinicFlow staff app. Pure Rust (Leptos). Same build for the web (PWA) and inside the Tauri apps.

mod api;
mod app;
mod model;
mod pages;
mod signup;
mod util;

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(app::App);
}
