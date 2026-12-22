//! ClinicFlow server.
//!
//! Cloud:  CONTROL_DATABASE_URL=postgres://… CLINICFLOW_SEAL_KEY=… clinicflow-server
//! Hub / demo on this machine (SQLite in ./data): clinicflow-server --demo
//!
//! Options: --listen 0.0.0.0:7420   --data ./data   --ui ./dist   --demo

use clinicflow_api::{AppState, router};
use clinicflow_notify::whatsapp::WhatsApp;
use clinicflow_notify::{Config, Driver, FakeGraph, Graph, MetaGraph};
use clinicflow_store::repo::demo;
use clinicflow_store::{Db, Sealer, Tenants};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

struct Args {
    listen: String,
    data: PathBuf,
    ui: Option<PathBuf>,
    demo: bool,
}

fn args() -> Args {
    let mut a = Args { listen: std::env::var("LISTEN").unwrap_or_else(|_| "127.0.0.1:7420".into()), data: PathBuf::from("data"), ui: None, demo: false };
    let mut it = std::env::args().skip(1);
    while let Some(x) = it.next() {
        match x.as_str() {
            "--listen" => a.listen = it.next().unwrap_or(a.listen),
            "--data" => a.data = it.next().map(PathBuf::from).unwrap_or(a.data),
            "--ui" => a.ui = it.next().map(PathBuf::from),
            "--demo" => a.demo = true,
            "-h" | "--help" => {
                println!("clinicflow-server [--listen ADDR] [--data DIR] [--ui DIR] [--demo]");
                std::process::exit(0);
            }
            other => eprintln!("ignoring unknown option {other}"),
        }
    }
    a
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

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,sqlx=warn".into())).init();
    let a = args();
    std::fs::create_dir_all(&a.data).expect("create data folder");
    let device = device_id(&a.data);
    let control_url = std::env::var("CONTROL_DATABASE_URL").unwrap_or_else(|_| format!("sqlite://{}/control.db", a.data.display()));
    let control = Db::connect(&control_url, &device).await.expect("connect control database");
    control.migrate_control().await.expect("migrate control database");
    let tenants = Tenants::new(control, sealer(&a.data));

    if a.demo {
        let t = match tenants.by_slug("demo").await {
            Ok(t) => t,
            Err(_) => tenants.create("demo", "Al Shifa Clinic (demo)", &format!("sqlite://{}/tenant-demo.db", a.data.display()), "booking,reception,billing,pharmacy,whatsapp", 2).await.expect("create demo tenant"),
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
    let listener = tokio::net::TcpListener::bind(&a.listen).await.expect("bind");
    tracing::info!("ClinicFlow listening on http://{}", a.listen);
    axum::serve(listener, app).with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
    .expect("server");
}
