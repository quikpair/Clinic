//! ClinicFlow server as a library: the `clinicflow-server` binary and the desktop app (clinic hub) both call [`run`].

use clinicflow_abdm::Abdm;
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
    /// Databases given by the caller (the desktop app's own PostgreSQL); otherwise from the environment.
    pub databases: Option<Databases>,
    /// Offer "Set up this clinic" while no company exists (desktop app).
    pub first_run_setup: bool,
}

/// Where the server keeps its data when the caller decides (desktop app, D-10).
#[derive(Clone, Debug)]
pub struct Databases {
    /// The control database (companies, where their data lives).
    pub control: String,
    /// A PostgreSQL server where each company's own database is created.
    pub server: String,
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
    let env = |k: &str| std::env::var(k).ok().filter(|s| !s.trim().is_empty());
    let control_url = match &a.databases {
        Some(d) => d.control.clone(),
        None => env("CONTROL_DATABASE_URL").unwrap_or_else(|| format!("sqlite://{}/control.db", a.data.display())),
    };
    let control = Db::connect(&control_url, &device).await.expect("connect control database");
    control.migrate_control().await.expect("migrate control database");
    let tenant_server = a.databases.as_ref().map(|d| d.server.clone()).or_else(|| env("TENANT_DATABASE_SERVER"));
    let places = clinicflow_store::Places { shared: env("SHARED_DATABASE_URL"), server: tenant_server.clone() };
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
                    &match tenant_server.clone() {
                        Some(server) => clinicflow_store::tenants::create_postgres_database(&server, "clinicflow_t_demo").await.expect("create demo database"),
                        None => format!("sqlite://{}/tenant-demo.db", a.data.display()),
                    },
                    "booking,reception,billing,pharmacy,laboratory,radiology,whatsapp,patient_portal,interoperability,abdm,ai_connectors,hrm,expenses",
                    2,
                )
                .await
                .expect("create demo tenant"),
        };
        // Demo clinics made before a module existed get it (laboratory came in port step 6).
        let mut t = t;
        for m in ["laboratory", "radiology", "patient_portal", "interoperability", "abdm", "ai_connectors", "hrm", "expenses"] {
            if !t.has_module(m) {
                t = tenants.add_module(&t, m).await.expect("add a module to the demo");
            }
        }
        let db = tenants.db(&t).await.expect("open demo database");
        demo::top_up(&db).await.expect("top up demo");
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
    // SMS and email for patients WhatsApp does not reach. The demo sends to nobody.
    let sms = clinicflow_notify::reach::Msg91::from_env().filter(|_| !a.demo).map(|s| Arc::new(s) as Arc<dyn clinicflow_notify::reach::Sms>);
    let mail = clinicflow_notify::reach::Smtp::from_env().filter(|_| !a.demo).map(|m| Arc::new(m) as Arc<dyn clinicflow_notify::reach::Mail>);
    let whatsapp = WhatsApp::new(cfg, graph, tenants.clone()).with_reach(sms, mail, env("PUBLIC_URL"));

    // Paying online (port step 9h): only the demo has a stand-in, so nobody can pretend to pay a real bill.
    let gateway: Arc<dyn clinicflow_notify::pay::Gateway> = if a.demo {
        Arc::new(clinicflow_notify::pay::FakeGateway::default())
    } else {
        Arc::new(clinicflow_notify::pay::Razorpay::new(&env("RAZORPAY_BASE_URL").unwrap_or_else(|| "https://api.razorpay.com/v1".into())))
    };
    let payments = clinicflow_notify::pay::Payments::new(gateway, tenants.clone(), env("PUBLIC_URL")).with_own_keys(
        env("PLATFORM_RAZORPAY_KEY_ID").or_else(|| a.demo.then(|| "rzp_test_demo".into())),
        env("PLATFORM_RAZORPAY_KEY_SECRET").or_else(|| a.demo.then(|| "demo".into())),
    );
    let whatsapp = whatsapp.with_payments(payments.clone());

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

    let worker = payments.clone();
    tokio::spawn(async move {
        loop {
            if let Err(e) = worker.sweep().await {
                tracing::warn!(error = %e, "online payments not checked");
            }
            tokio::time::sleep(Duration::from_secs(120)).await;
        }
    });

    // ClinicFlow's own bills: months that ended are billed and the next one starts.
    let worker = tenants.clone();
    tokio::spawn(async move {
        loop {
            if let Err(e) = clinicflow_store::plans::roll(&worker, &clinicflow_store::today()).await {
                tracing::warn!(error = %e, "plan months not closed");
            }
            tokio::time::sleep(Duration::from_secs(3600)).await;
        }
    });

    // ABDM (port step 9f): the demo talks to a stand-in unless ABDM_DRIVER says otherwise.
    let driver = env("ABDM_DRIVER").unwrap_or_else(|| if a.demo { "fake" } else { "v3" }.into());
    let abdm = Abdm::new(
        match driver.as_str() {
            "fake" => {
                tracing::warn!("ABDM is in practice mode (nothing reaches ABDM). Set ABDM_DRIVER=v3 for the real gateway.");
                Arc::new(clinicflow_abdm::Fake::from_env())
            }
            _ => Arc::new(clinicflow_abdm::Http::default()),
        },
        tenants.clone(),
    );
    let worker = abdm.clone();
    tokio::spawn(async move {
        loop {
            if let Err(e) = worker.tick().await {
                tracing::warn!(error = %e, "ABDM tick failed");
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });

    // Desktop app: keep a connected clinic PC in step with ClinicFlow online (doc 03).
    if a.first_run_setup {
        if let Err(e) = tenants.clear_unfinished(&a.data.join("files")).await {
            tracing::warn!(error = %e, "a set-up that did not finish could not be cleared");
        }
        tokio::spawn(clinicflow_api::sync::forever(tenants.clone(), a.data.join("files")));
        tokio::spawn(clinicflow_api::routes::this_pc::backups_forever(tenants.clone(), a.data.join("files")));
    }

    let max_discount_pct = std::env::var("MAX_DISCOUNT_PCT").ok().and_then(|v| v.parse().ok()).unwrap_or(20);
    let here = tenants.clone();
    let app = router(AppState {
        tenants,
        whatsapp,
        payments,
        abdm,
        max_discount_pct,
        ui_dir: a.ui,
        first_run_setup: a.first_run_setup,
        files_dir: a.data.join("files"),
        links: Default::default(),
        tickets: Default::default(),
    });
    let listener = tokio::net::TcpListener::bind(&a.listen).await?;
    tracing::info!("ClinicFlow listening on http://{}", a.listen);
    // Desktop app, open to the clinic network: other PCs find it by itself.
    let _seen = if a.first_run_setup && !a.listen.starts_with("127.") {
        let name = here.list().await.ok().and_then(|l| l.into_iter().next()).map(|t| t.name).unwrap_or_else(|| "Clinic PC".into());
        listener.local_addr().ok().and_then(|at| clinicflow_api::routes::this_pc::announce(&name, at.port()))
    } else {
        None
    };
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
}
