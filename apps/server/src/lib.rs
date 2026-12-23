//! ClinicFlow server as a library: the `clinicflow-server` binary and the desktop app (clinic hub) both call [`run`].

use clinicflow_api::{AppState, router};
use clinicflow_notify::whatsapp::WhatsApp;
use clinicflow_notify::{Config, Driver, FakeGraph, Graph, MetaGraph};
use clinicflow_store::repo::demo;
use clinicflow_store::{Db, Sealer, Tenants};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Options {
    /// Address to listen on, e.g. 127.0.0.1:7420 (0.0.0.0:7420 for a hub other devices reach).
    pub listen: String,
    /// Folder for SQLite databases, the sealing key and the device id.
    pub data: PathBuf,
    /// Built web app to serve at `/`.
    pub ui: Option<PathBuf>,
    /// Create and fill the demo clinic.
    pub demo: bool,
}

/// The sealing key: from `CLINICFLOW_SEAL_KEY`, or kept in the data folder for a hub / demo.
fn sealer(data: &std::path::Path) -> Sealer {
    if let Ok(k) = std::env::var("CLINICFLOW_SEAL_KEY") {
        return Sealer::from_base64(&k).expect("CLINICFLOW_SEAL_KEY must be base64 of 32 bytes");
    }
    let path = data.join("seal.key");
    let key = std::fs::read_to_string(&path).unwrap_or_else(|_| {
        let k = Sealer::generate_base64();
        std::fs::write(&path, &k).expect("write seal.key");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        k
    });
    Sealer::from_base64(&key).expect("seal.key")
}

fn device_id(data: &std::path::Path) -> String {
    let path = data.join("device.id");
    std::fs::read_to_string(&path).map(|s| s.trim().to_owned()).unwrap_or_else(|_| {
        let id = format!("node-{}", clinicflow_domain::new_id());
        let _ = std::fs::write(&path, &id);
        id
    })
}

/// Databases: `CONTROL_DATABASE_URL` (default: SQLite in the data folder). New tenant databases go on the Postgres
/// server `TENANT_DATABASE_SERVER` when set (e.g. `postgres://clinicflow2@127.0.0.1/postgres`), else SQLite files.
/// `SHARED_DATABASE_URL` is the common company database (one schema per company). Super admin: `/platform`.
pub async fn run(a: Options) -> std::io::Result<()> {
    std::fs::create_dir_all(&a.data).expect("create data folder");
    let device = device_id(&a.data);
    let control_url = std::env::var("CONTROL_DATABASE_URL").unwrap_or_else(|_| format!("sqlite://{}/control.db", a.data.display()));
    let control = Db::connect(&control_url, &device).await.expect("connect control database");
    control.migrate_control().await.expect("migrate control database");
    let env = |k: &str| std::env::var(k).ok().filter(|s| !s.trim().is_empty());
    let places = clinicflow_store::Places { shared: env("SHARED_DATABASE_URL"), server: env("TENANT_DATABASE_SERVER") };
    let tenants = Tenants::new(control.clone(), sealer(&a.data)).with_places(places);

    // The first super admin, only from the environment: there is no default password (doc 18).
    if let (Some(email), Some(password)) = (env("SUPER_ADMIN_EMAIL"), env("SUPER_ADMIN_PASSWORD")) {
        match clinicflow_store::platform::ensure_first_admin(&control, &email, "Super admin", &password).await {
            Ok(true) => tracing::info!("super admin created from SUPER_ADMIN_EMAIL"),
            Ok(false) => {}
            Err(e) => tracing::warn!(error = %e, "could not create the super admin"),
        }
    }

    if a.demo {
        let t = match tenants.by_slug("demo").await {
            Ok(t) => t,
            Err(_) => tenants
                .create(
                    "demo",
                    "Al Shifa Clinic (demo)",
                    &match std::env::var("TENANT_DATABASE_SERVER").ok().filter(|s| !s.is_empty()) {
                        Some(server) => clinicflow_store::tenants::create_postgres_database(&server, "clinicflow_t_demo").await.expect("create demo database"),
                        None => format!("sqlite://{}/tenant-demo.db", a.data.display()),
                    },
                    "booking,reception,billing,pharmacy,whatsapp",
                    2,
                )
                .await
                .expect("create demo tenant"),
        };
        let db = tenants.db(&t).await.expect("open demo database");
        if demo::seed(&db).await.expect("seed demo") {
            tracing::info!("demo clinic ready: clinic 'demo', logins reception@demo / pharmacy@demo / admin@demo, password {}", demo::PASSWORD);
        }
    }

    let cfg = Config::from_env();
    let graph: Arc<dyn Graph> = match (cfg.driver, &cfg.app_id, &cfg.app_secret) {
        (Driver::Meta, Some(id), Some(secret)) => Arc::new(MetaGraph::new(&cfg.graph_url, &cfg.graph_version, id, secret)),
        (Driver::Meta, _, _) => panic!("WHATSAPP_DRIVER=meta needs WHATSAPP_APP_ID and WHATSAPP_APP_SECRET"),
        _ => {
            tracing::warn!("WhatsApp is using the fake driver (nothing reaches Meta). Set WHATSAPP_DRIVER=meta in production.");
            Arc::new(FakeGraph::default())
        }
    };
    let whatsapp = WhatsApp::new(cfg, graph, tenants.clone());

    // Background worker: WhatsApp inbox and outbox for every tenant.
    let worker = whatsapp.clone();
    tokio::spawn(async move {
        loop {
            if let Err(e) = worker.tick().await {
                tracing::warn!(error = %e, "worker tick failed");
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    });

    let max_discount_pct = std::env::var("MAX_DISCOUNT_PCT").ok().and_then(|v| v.parse().ok()).unwrap_or(20);
    let app = router(AppState { tenants, whatsapp, max_discount_pct, ui_dir: a.ui });
    let listener = tokio::net::TcpListener::bind(&a.listen).await?;
    tracing::info!("ClinicFlow listening on http://{}", a.listen);
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
}
