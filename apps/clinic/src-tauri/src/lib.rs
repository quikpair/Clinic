//! ClinicFlow app shell. The screens are the same Leptos app as the web (apps/clinic-ui).
//!
//! Desktop (D-10): the app carries its own PostgreSQL. On start it unpacks PostgreSQL into the app's data folder
//! (first run only), starts it on this computer only (127.0.0.1), then starts the clinic server against it on
//! 127.0.0.1:7420. With no clinic yet, the screens offer "Set up this clinic". When the app quits, PostgreSQL stops.
//! To let other devices in the clinic use this computer, create a file named `hub-lan` in the data folder: the
//! clinic server then listens on the clinic network (0.0.0.0:7420). PostgreSQL itself is never on the network.
//! Phones and tablets connect to a hub or to ClinicFlow cloud (Sign in → Change server).

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ =
        tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,sqlx=warn".into())).try_init();
    let context = tauri::generate_context!();
    // Release builds name the releases repository and carry the update key; local builds have no updater.
    let _updates = context.config().plugins.0.contains_key("updater");
    #[allow(unused_mut)]
    let mut builder = tauri::Builder::default();
    #[cfg(desktop)]
    if _updates {
        builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    }
    let app = builder
        .setup(move |_app| {
            #[cfg(desktop)]
            {
                desktop::start(_app)?;
                if _updates {
                    updates::watch(_app);
                }
            }
            Ok(())
        })
        .build(context)
        .expect("ClinicFlow failed to start");
    app.run(|_app, _event| {
        #[cfg(desktop)]
        if let tauri::RunEvent::Exit = _event {
            updates::install_waiting(_app);
            desktop::stop(_app);
        }
    });
}

/// Auto-update (same as the Billing app): check the releases repository at start and every 4 hours, download a
/// newer version quietly, and install it when the app quits, so nobody is interrupted in the middle of a visit.
/// The data folder (PostgreSQL included) is never touched by an update.
#[cfg(desktop)]
mod updates {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tauri::Manager;
    use tauri_plugin_updater::{Update, UpdaterExt};

    /// A downloaded update and its bytes.
    type Ready = Option<(Update, Vec<u8>)>;

    #[derive(Clone, Default)]
    struct Waiting(Arc<Mutex<Ready>>);

    pub fn watch(app: &tauri::App) {
        let waiting = Waiting::default();
        app.manage(waiting.clone());
        let handle = app.handle().clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(60)).await;
            loop {
                if let Err(e) = fetch(&handle, &waiting).await {
                    tracing::warn!(error = %e, "update check failed");
                }
                tokio::time::sleep(Duration::from_secs(4 * 3600)).await;
            }
        });
    }

    async fn fetch(app: &tauri::AppHandle, waiting: &Waiting) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let Some(update) = app.updater()?.check().await? else { return Ok(()) };
        let have = waiting.0.lock().map(|w| w.as_ref().map(|(u, _)| u.version.clone())).unwrap_or(None);
        if have.as_deref() == Some(update.version.as_str()) {
            return Ok(());
        }
        tracing::info!(version = %update.version, "downloading update; it installs when ClinicFlow is closed");
        let bytes = update.download(|_, _| {}, || {}).await?;
        if let Ok(mut w) = waiting.0.lock() {
            *w = Some((update, bytes));
        }
        Ok(())
    }

    pub fn install_waiting(app: &tauri::AppHandle) {
        let Some(waiting) = app.try_state::<Waiting>() else { return };
        let next = waiting.0.lock().ok().and_then(|mut w| w.take());
        if let Some((update, bytes)) = next {
            tracing::info!(version = %update.version, "installing update");
            if let Err(e) = update.install(bytes) {
                tracing::warn!(error = %e, "update did not install; it will be downloaded again");
            }
        }
    }
}

#[cfg(desktop)]
mod desktop {
    use postgresql_embedded::{PostgreSQL, Settings, Status};
    use rand::RngCore;
    use std::collections::HashMap;
    use std::path::Path;
    use std::sync::Arc;
    use tauri::Manager;
    use tokio::sync::Mutex;

    /// The app's PostgreSQL, kept so it can be stopped when the app quits.
    #[derive(Clone, Default)]
    pub struct Db(pub Arc<Mutex<Option<PostgreSQL>>>);

    /// PostgreSQL listens here, on this computer only.
    const PG_PORT: u16 = 7421;
    const CONTROL_DB: &str = "clinicflow_control";

    pub fn start(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
        let db = Db::default();
        app.manage(db.clone());
        if std::env::var("CLINICFLOW_HUB").as_deref() == Ok("0") {
            return Ok(());
        }
        let data = app.path().app_data_dir()?;
        std::fs::create_dir_all(&data)?;
        let lan = data.join("hub-lan").exists();
        tauri::async_runtime::spawn(async move {
            let databases = match start_postgres(&data, &db).await {
                Ok(d) => d,
                Err(e) => {
                    tracing::error!(error = %e, "PostgreSQL did not start; ClinicFlow cannot keep data on this computer");
                    return;
                }
            };
            let opts = clinicflow_server::Options {
                listen: if lan { "0.0.0.0:7420".into() } else { "127.0.0.1:7420".into() },
                data,
                ui: None,
                demo: std::env::var("CLINICFLOW_DEMO").as_deref() == Ok("1"),
                databases: Some(databases),
                first_run_setup: true,
            };
            if let Err(e) = clinicflow_server::run(opts).await {
                // Another ClinicFlow already uses the port: the screens use that one.
                tracing::warn!(error = %e, "clinic server not started");
            }
        });
        Ok(())
    }

    /// Stop PostgreSQL cleanly when the app quits (a hard stop is also safe: PostgreSQL replays its log next start).
    pub fn stop(app: &tauri::AppHandle) {
        if let Some(db) = app.try_state::<Db>() {
            let db = db.inner().clone();
            tauri::async_runtime::block_on(async move {
                if let Some(pg) = db.0.lock().await.take()
                    && let Err(e) = pg.stop().await
                {
                    tracing::warn!(error = %e, "PostgreSQL did not stop cleanly");
                }
            });
        }
    }

    /// The database password, made once per computer and kept in the data folder (owner-only on Mac and Linux).
    fn password(data: &Path) -> std::io::Result<String> {
        let file = data.join("postgres-password");
        if let Ok(p) = std::fs::read_to_string(&file)
            && !p.trim().is_empty()
        {
            return Ok(p.trim().to_owned());
        }
        let mut raw = [0u8; 24];
        rand::thread_rng().fill_bytes(&mut raw);
        let p = hex::encode(raw);
        std::fs::write(&file, &p)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(p)
    }

    async fn start_postgres(data: &Path, db: &Db) -> Result<clinicflow_server::Databases, Box<dyn std::error::Error + Send + Sync>> {
        let settings = Settings {
            installation_dir: data.join("postgresql"),
            data_dir: data.join("pgdata"),
            password_file: data.join("pgdata.pass"),
            host: "127.0.0.1".into(),
            port: PG_PORT,
            username: "postgres".into(),
            password: password(data)?,
            temporary: false,
            // The first start unpacks PostgreSQL and creates its data folder: slow on some PCs.
            timeout: Some(std::time::Duration::from_secs(300)),
            // Safe on a power cut (the library turns fsync off by default), and never on the network.
            configuration: HashMap::from([("fsync".to_owned(), "on".to_owned()), ("listen_addresses".to_owned(), "127.0.0.1".to_owned())]),
            ..Settings::default()
        };
        let mut pg = PostgreSQL::new(settings);
        pg.setup().await?;
        // Left running after a crash (or a stale lock after a power cut): stop it first, then start cleanly.
        if pg.status() == Status::Started {
            let _ = pg.stop().await;
        }
        pg.start().await?;
        if !pg.database_exists(CONTROL_DB).await? {
            pg.create_database(CONTROL_DB).await?;
        }
        let s = pg.settings();
        let databases = clinicflow_server::Databases { control: s.url(CONTROL_DB), server: s.url("postgres") };
        tracing::info!(port = PG_PORT, "PostgreSQL started");
        *db.0.lock().await = Some(pg);
        Ok(databases)
    }
}
