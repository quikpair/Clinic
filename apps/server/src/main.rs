//! ClinicFlow server.
//!
//! Cloud:  CONTROL_DATABASE_URL=postgres://… CLINICFLOW_SEAL_KEY=… clinicflow-server
//! Hub / demo on this machine (SQLite in ./data): clinicflow-server --demo
//!
//! Options: --listen 0.0.0.0:7420   --data ./data   --ui ./dist   --demo   --first-run (as the desktop app)

use clinicflow_api::logs::DayLog;
use clinicflow_server::{Options, run};
use std::path::PathBuf;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

fn args() -> Options {
    let mut a = Options {
        listen: std::env::var("LISTEN").unwrap_or_else(|_| "127.0.0.1:7420".into()),
        data: PathBuf::from("data"),
        ui: None,
        demo: false,
        databases: None,
        first_run_setup: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(x) = it.next() {
        match x.as_str() {
            "--listen" => a.listen = it.next().unwrap_or(a.listen),
            "--data" => a.data = it.next().map(PathBuf::from).unwrap_or(a.data),
            "--ui" => a.ui = it.next().map(PathBuf::from),
            "--demo" => a.demo = true,
            // Act like the desktop app: "Set up this clinic" / "Connect this PC" while empty, and sync with the cloud.
            "--first-run" => a.first_run_setup = true,
            "-h" | "--help" => {
                println!("clinicflow-server [--listen ADDR] [--data DIR] [--ui DIR] [--demo] [--first-run]");
                std::process::exit(0);
            }
            other => eprintln!("ignoring unknown option {other}"),
        }
    }
    a
}

#[tokio::main]
async fn main() {
    let a = args();
    // Also into a file for each day, for super admin › Logs.
    let log = DayLog::new(a.data.join("logs"));
    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,sqlx=warn".into()))
        .with(tracing_subscriber::fmt::layer().with_ansi(false).with_writer(move || log.clone()))
        .with(tracing_subscriber::fmt::layer())
        .init();
    if let Err(e) = run(a).await {
        eprintln!("ClinicFlow stopped: {e}");
        std::process::exit(1);
    }
}
