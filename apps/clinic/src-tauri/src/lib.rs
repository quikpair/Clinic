//! ClinicFlow app shell. The screens are the same Leptos app as the web (apps/clinic-ui).
//!
//! Desktop: starts the clinic hub inside the app (SQLite in the app's data folder) on 127.0.0.1:7420, so this
//! computer keeps working without internet. To let other devices in the clinic use this computer as their hub,
//! create a file named `hub-lan` in the data folder: the hub then listens on the clinic network (0.0.0.0:7420).
//! Phones and tablets connect to a hub or to ClinicFlow cloud (Sign in → Change server).

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,sqlx=warn".into())).try_init();
    tauri::Builder::default()
        .setup(|_app| {
            #[cfg(desktop)]
            start_hub(_app)?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("ClinicFlow failed to start");
}

#[cfg(desktop)]
fn start_hub(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    use tauri::Manager;
    if std::env::var("CLINICFLOW_HUB").as_deref() == Ok("0") {
        return Ok(());
    }
    let data = app.path().app_data_dir()?;
    std::fs::create_dir_all(&data)?;
    let lan = data.join("hub-lan").exists();
    let opts = clinicflow_server::Options {
        listen: if lan { "0.0.0.0:7420".into() } else { "127.0.0.1:7420".into() },
        data,
        ui: None,
        demo: std::env::var("CLINICFLOW_DEMO").as_deref() == Ok("1"),
    };
    tauri::async_runtime::spawn(async move {
        if let Err(e) = clinicflow_server::run(opts).await {
            // Another ClinicFlow (or hub) already uses the port: the screens use that one.
            tracing::warn!(error = %e, "clinic hub not started");
        }
    });
    Ok(())
}
