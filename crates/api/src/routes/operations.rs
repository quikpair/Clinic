//! Super admin › Backups, Server and Logs (mock-up tasks-kiosk-portal-operations.html). Backups are made by
//! `deploy/backup.sh` as root: this server only reads its list and asks for one by leaving a file.

use super::platform::PlatformAuth;
use crate::error::ApiResult;
use crate::{ApiError, AppState, logs};
use axum::extract::{Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_store::{day_ms, now_ms, platform, storage};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/platform/backups", get(backups))
        .route("/platform/backups/now", post(back_up_now))
        .route("/platform/server", get(server))
        .route("/platform/logs", get(log_lines))
        .route("/platform/logs/download", post(log_download))
}

static STARTED: OnceLock<i64> = OnceLock::new();

pub(super) fn started() {
    STARTED.get_or_init(now_ms);
}

pub(super) fn started_at() -> Option<i64> {
    STARTED.get().copied()
}

/// The data folder (`files_dir` is inside it).
pub(super) fn data(s: &AppState) -> &Path {
    s.files_dir.parent().unwrap_or(Path::new("."))
}

// ---------------------------------------------------------------- backups

/// How many good ones backup.sh keeps.
const KEEP: usize = 14;
const HOUR: i64 = 3_600_000;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Backup {
    /// Its folder's name: the UTC time it started, `2026-12-24T2110Z`.
    pub folder: String,
    pub at: i64,
    pub good: bool,
    pub size: String,
    pub databases: i64,
    /// Why it failed.
    pub why: String,
}

/// `2026-12-24T2110Z`
fn stamp_ms(s: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| s.get(r).and_then(|v| v.parse::<i64>().ok());
    (s.len() == 16 && s.ends_with('Z')).then_some(())?;
    // day_ms is midnight in India, five and a half hours before UTC's.
    Some(day_ms(&s[..10]) + 19_800_000 + (n(11..13)? * 60 + n(13..15)?) * 60_000)
}

/// backup.sh's history.log, newest first: `<time> ok 412M 14 databases` or `<time> failed <why>`.
fn history(text: &str) -> Vec<Backup> {
    let mut v: Vec<Backup> = text
        .lines()
        .filter_map(|l| {
            let mut p = l.splitn(3, ' ');
            let (folder, how, rest) = (p.next()?, p.next()?, p.next().unwrap_or_default());
            let good = how == "ok";
            let mut r = rest.split(' ');
            let (size, databases) = if good { (r.next().unwrap_or_default(), r.next().and_then(|n| n.parse().ok()).unwrap_or(0)) } else { ("", 0) };
            Some(Backup {
                at: stamp_ms(folder)?,
                folder: folder.into(),
                good,
                size: size.into(),
                databases,
                why: if good { String::new() } else { rest.into() },
            })
        })
        .collect();
    v.sort_by_key(|b| std::cmp::Reverse(b.at));
    // Older ones are no longer on the server.
    let oldest = v.iter().filter(|b| b.good).nth(KEEP - 1).map_or(0, |b| b.at);
    v.retain(|b| b.at >= oldest);
    v
}

fn warning(list: &[Backup], now: i64) -> Option<String> {
    match list.first() {
        Some(b) if !b.good => Some("The last backup failed.".into()),
        Some(b) if now - b.at > 26 * HOUR => Some("Last night's backup did not run.".into()),
        Some(_) => None,
        None => Some("No backup has been made yet.".into()),
    }
}

/// The folder backup.sh writes its list to; None where backups are not set up (a clinic's own PC, a test).
fn status_dir() -> Option<PathBuf> {
    std::env::var("BACKUP_STATUS").ok().filter(|d| !d.is_empty()).map(PathBuf::from)
}

fn known(dir: &Path) -> Vec<Backup> {
    history(&std::fs::read_to_string(dir.join("history.log")).unwrap_or_default())
}

pub(super) fn backup_warning() -> Option<String> {
    warning(&known(&status_dir()?), now_ms())
}

fn request(s: &AppState) -> PathBuf {
    data(s).join("backup-request")
}

async fn backups(State(s): State<AppState>, _a: PlatformAuth) -> ApiResult<Json<Value>> {
    let Some(dir) = status_dir() else { return Ok(Json(json!({"data": {"set_up": false}}))) };
    let list = known(&dir);
    Ok(Json(json!({"data": {
        "set_up": true,
        "running": dir.join("running").exists() || request(&s).exists(),
        "warning": warning(&list, now_ms()),
        "backups": list,
        "folder": "/var/backups/clinicflow2",
    }})))
}

async fn back_up_now(State(s): State<AppState>, a: PlatformAuth) -> ApiResult<Json<Value>> {
    let dir = status_dir().ok_or_else(|| ApiError::invalid("Backups are not set up on this server"))?;
    if dir.join("running").exists() || request(&s).exists() {
        return Err(clinicflow_store::StoreError::Conflict("A backup is being made now".into()).into());
    }
    std::fs::write(request(&s), "").map_err(|e| {
        tracing::error!(error = %e, "backup not asked for");
        ApiError::invalid("The backup could not be started. See Logs.")
    })?;
    platform::audit(s.tenants.control(), Some(&a.admin.id), "backup.now", None, "").await?;
    Ok(Json(json!({"data": true})))
}

// ---------------------------------------------------------------- server

#[derive(Debug, Clone, PartialEq, Serialize)]
struct Use {
    used: i64,
    total: i64,
}

/// `df -kP` of one folder, in bytes.
fn disk_of(text: &str) -> Option<Use> {
    let p: Vec<i64> = text.lines().nth(1)?.split_whitespace().filter_map(|w| w.parse().ok()).collect();
    // Blocks, used, available. Some space is kept for root, so what counts is used against used + available.
    let (used, free) = (*p.get(1)?, *p.get(2)?);
    Some(Use { used: used * 1024, total: (used + free) * 1024 })
}

/// /proc/meminfo, in bytes.
fn memory_of(text: &str) -> Option<Use> {
    let kb = |k: &str| text.lines().find(|l| l.starts_with(k))?.split_whitespace().nth(1)?.parse::<i64>().ok();
    let (total, free) = (kb("MemTotal:")?, kb("MemAvailable:")?);
    Some(Use { used: (total - free) * 1024, total: total * 1024 })
}

/// The first line of /proc/stat: (busy, all) since the start.
fn ticks_of(text: &str) -> Option<(i64, i64)> {
    let n: Vec<i64> = text.lines().next()?.strip_prefix("cpu ")?.split_whitespace().take(8).filter_map(|w| w.parse().ok()).collect();
    let all: i64 = n.iter().sum();
    Some((all - n.get(3)? - n.get(4)?, all))
}

async fn processor() -> Option<i64> {
    let read = || ticks_of(&std::fs::read_to_string("/proc/stat").ok()?);
    let a = read()?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let b = read()?;
    Some((b.0 - a.0) * 100 / (b.1 - a.1).max(1))
}

fn disk(dir: &Path) -> Option<Use> {
    let out = std::process::Command::new("df").arg("-kP").arg(dir).env("LC_ALL", "C").output().ok()?;
    disk_of(&String::from_utf8_lossy(&out.stdout))
}

/// `releases/<name>/`, when this server runs from one.
pub(super) fn release_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().and_then(|p| p.canonicalize()).ok()?;
    exe.parent().filter(|d| d.parent().and_then(Path::file_name).is_some_and(|n| n == "releases")).map(Path::to_owned)
}

/// The release's name, else the version.
pub(super) fn version() -> String {
    release_dir().as_deref().and_then(Path::file_name).and_then(|n| n.to_str()).unwrap_or(env!("CARGO_PKG_VERSION")).to_owned()
}

#[derive(Default, Serialize)]
struct Waiting {
    whatsapp: i64,
    email: i64,
    oldest: Option<i64>,
    last_file: Option<i64>,
    /// Companies whose database did not answer.
    unreachable: Vec<String>,
}

async fn waiting(s: &AppState) -> ApiResult<Waiting> {
    let mut w = Waiting::default();
    for t in s.tenants.all_active().await? {
        let one = async {
            let db = s.tenants.db(&t).await?;
            let jobs = clinicflow_store::outbox::waiting(&db).await?;
            Ok::<_, clinicflow_store::StoreError>((jobs, clinicflow_store::outbox::last_file(&db).await?))
        };
        match tokio::time::timeout(Duration::from_secs(5), one).await {
            Ok(Ok((jobs, file))) => {
                for (kind, n, since) in jobs {
                    match kind.split('.').next() {
                        Some("whatsapp") => w.whatsapp += n,
                        Some("mail") => w.email += n,
                        _ => continue,
                    }
                    w.oldest = Some(w.oldest.map_or(since, |o| o.min(since)));
                }
                w.last_file = w.last_file.max(file);
            }
            _ => w.unreachable.push(t.name),
        }
    }
    Ok(w)
}

async fn server(State(s): State<AppState>, _a: PlatformAuth) -> ApiResult<Json<Value>> {
    let dir = data(&s).to_owned();
    let (cpu, w, db) = tokio::join!(processor(), waiting(&s), s.tenants.database_facts());
    let disk = tokio::task::spawn_blocking(move || disk(&dir)).await.ok().flatten();
    let memory = std::fs::read_to_string("/proc/meminfo").ok().and_then(|t| memory_of(&t));
    let storage: Vec<Value> = storage::list(s.tenants.control())
        .await?
        .into_iter()
        .filter(|a| a.is_on == 1)
        .map(|a| json!({"label": a.label, "error": a.failed_at.filter(|t| now_ms() - t < 24 * HOUR).and(a.last_error)}))
        .collect();
    let last = status_dir().and_then(|d| known(&d).into_iter().find(|b| b.good)).map(|b| b.size);
    Ok(Json(json!({"data": {
        "processor": cpu, "memory": memory, "disk": disk, "database": db?, "version": version(),
        "started": STARTED.get(), "waiting": w?, "storage": storage, "last_backup": last,
    }})))
}

// ---------------------------------------------------------------- logs

fn log_dir(s: &AppState) -> PathBuf {
    data(s).join("logs")
}

#[derive(Deserialize)]
struct Find {
    #[serde(default)]
    day: String,
    #[serde(default)]
    q: String,
    #[serde(default)]
    all: bool,
}

async fn log_lines(State(s): State<AppState>, _a: PlatformAuth, Query(f): Query<Find>) -> ApiResult<Json<Value>> {
    let dir = log_dir(&s);
    let days = logs::days(&dir);
    let day = if f.day.is_empty() { days.first().cloned().unwrap_or_default() } else { f.day };
    let lines = match logs::file(&dir, &day) {
        Some(p) => tokio::task::spawn_blocking(move || logs::read(&p, &f.q, f.all, 300)).await.ok().and_then(Result::ok).unwrap_or_default(),
        None => vec![],
    };
    Ok(Json(json!({"data": {"days": days, "day": day, "lines": lines}})))
}

#[derive(Deserialize)]
struct Day {
    day: String,
}

async fn log_download(State(s): State<AppState>, a: PlatformAuth, Json(d): Json<Day>) -> ApiResult<Json<Value>> {
    let from = logs::file(&log_dir(&s), &d.day).ok_or(clinicflow_store::StoreError::NotFound)?;
    // A copy, because the file handed out is removed once it is taken.
    let copy = std::env::temp_dir().join(format!("clinicflow-log-{}.txt", clinicflow_domain::new_id()));
    tokio::fs::copy(&from, &copy).await.map_err(|e| {
        tracing::error!(error = %e, "log not copied");
        ApiError::invalid("The file could not be made. Try again.")
    })?;
    platform::audit(s.tenants.control(), Some(&a.admin.id), "logs.download", None, &d.day).await?;
    Ok(Json(json!({"data": {"url": super::export::offer(copy, format!("clinicflow-log-{}.txt", d.day))?}})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_list() {
        let mut text = String::new();
        for d in 1..=16 {
            text += &format!("2026-12-{d:02}T2110Z ok {d}M 14 databases\n");
        }
        text += "2026-12-17T2110Z failed No space left on device\n";
        let v = history(&text);
        assert_eq!((v.len(), v[0].good, v[0].why.as_str()), (KEEP + 1, false, "No space left on device"));
        assert_eq!((v[1].size.as_str(), v[1].databases), ("16M", 14));
        assert_eq!(v[0].at - v[1].at, 24 * HOUR);
        assert_eq!(stamp_ms("1970-01-02T0130Z"), Some(24 * HOUR + 90 * 60_000));
        assert!(warning(&v, v[0].at + HOUR).unwrap().contains("failed"));
        assert_eq!(warning(&v[1..], v[1].at + 24 * HOUR), None);
        assert!(warning(&v[1..], v[1].at + 30 * HOUR).unwrap().contains("did not run"));
        assert!(warning(&[], 0).is_some());
    }

    #[test]
    fn meters() {
        let df = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 1000 600 300 67% /\n";
        assert_eq!(disk_of(df), Some(Use { used: 600 * 1024, total: 900 * 1024 }));
        assert_eq!(memory_of("MemTotal: 100 kB\nMemFree: 5 kB\nMemAvailable: 40 kB\n"), Some(Use { used: 60 * 1024, total: 100 * 1024 }));
        assert_eq!(ticks_of("cpu  10 0 10 70 10 0 0 0 5 5\ncpu0 1\n"), Some((20, 100)));
        assert_eq!(ticks_of(""), None);
    }
}
