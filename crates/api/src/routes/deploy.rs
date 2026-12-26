//! Super admin › Deployment (mock-up super-admin-deployment.html): put a new version from GitHub live, or go back to
//! the one before. `deploy/deploy.sh` does the work as root; this server only reads what it writes to shared/deploy/
//! and asks by leaving a file, as for backups.

use super::platform::PlatformAuth;
use crate::error::ApiResult;
use crate::{ApiError, AppState};
use axum::extract::{Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use clinicflow_store::{StoreError, platform};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/platform/deploy", get(show))
        .route("/platform/deploy/check", post(check))
        .route("/platform/deploy/start", post(start))
        .route("/platform/deploy/back", post(back))
        .route("/platform/deploy/log", get(log))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct Step {
    key: String,
    /// waiting, running, done or failed
    state: String,
    started: i64,
    ended: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
struct Run {
    id: String,
    /// check, update or back
    action: String,
    /// running, ok or failed
    state: String,
    by: String,
    from: String,
    to: String,
    subject: String,
    started: i64,
    ended: i64,
    error: String,
    steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct Commit {
    sha: String,
    at: i64,
    subject: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
struct GitHub {
    checked: i64,
    branch: String,
    head: String,
    /// The live version is on GitHub, so `new` and `migrations` count from it.
    known: bool,
    new: i64,
    commits: Vec<Commit>,
    migrations: Vec<String>,
    tags: Vec<String>,
}

/// deploy.sh writes seconds.
fn ms(s: &str) -> i64 {
    s.parse::<i64>().unwrap_or(0) * 1000
}

fn pairs(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter_map(|l| l.split_once('='))
}

fn run_of(text: &str) -> Option<Run> {
    let mut r = Run::default();
    for (k, v) in pairs(text) {
        let own = || v.to_owned();
        match k {
            "id" => r.id = own(),
            "action" => r.action = own(),
            "state" => r.state = own(),
            "by" => r.by = own(),
            "from" => r.from = own(),
            "to" => r.to = own(),
            "subject" => r.subject = own(),
            "started" => r.started = ms(v),
            "ended" => r.ended = ms(v),
            "error" => r.error = own(),
            "step" => {
                let p: Vec<&str> = v.split(' ').collect();
                if let [key, state, started, ended] = p[..] {
                    r.steps.push(Step { key: key.into(), state: state.into(), started: ms(started), ended: ms(ended) });
                }
            }
            _ => {}
        }
    }
    (!r.id.is_empty()).then_some(r)
}

fn github_of(text: &str) -> Option<GitHub> {
    let mut g = GitHub::default();
    for (k, v) in pairs(text) {
        match k {
            "checked" => g.checked = ms(v),
            "branch" => g.branch = v.into(),
            "head" => g.head = v.chars().take(7).collect(),
            "known" => g.known = v == "1",
            "new" => g.new = v.parse().unwrap_or(0),
            "migration" => g.migrations.push(v.into()),
            "tag" => g.tags.push(v.into()),
            "commit" => {
                let mut p = v.splitn(3, ' ');
                if let (Some(sha), Some(at), Some(subject)) = (p.next(), p.next(), p.next()) {
                    g.commits.push(Commit { sha: sha.chars().take(7).collect(), at: ms(at), subject: subject.into() });
                }
            }
            _ => {}
        }
    }
    (g.checked > 0).then_some(g)
}

/// history.log, newest first.
fn history_of(text: &str) -> Vec<Run> {
    let one = |l: &str| {
        let p: Vec<&str> = l.split('\t').collect();
        let [id, action, state, from, to, by, started, ended, error] = p[..] else { return None };
        Some(Run {
            id: id.into(),
            action: action.into(),
            state: state.into(),
            from: from.into(),
            to: to.into(),
            by: by.into(),
            started: ms(started),
            ended: ms(ended),
            error: error.into(),
            ..Run::default()
        })
    };
    text.lines().rev().filter_map(one).take(20).collect()
}

/// A run's id, which also names its log: `20261226-061500`.
fn run_id(s: &str) -> bool {
    s.len() == 15 && s.bytes().enumerate().all(|(i, b)| if i == 8 { b == b'-' } else { b.is_ascii_digit() })
}

/// A branch, tag, commit or release name. deploy.sh checks again.
fn plain_name(s: &str) -> bool {
    s.len() <= 100
        && s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "._/-".contains(c))
        && !s.contains("..")
}

/// The last lines of a run's log.
fn tail(dir: &Path, id: &str, lines: usize) -> Vec<String> {
    let read = || {
        let mut f = std::fs::File::open(dir.join("logs").join(format!("{id}.log"))).ok()?;
        let size = f.metadata().ok()?.len();
        f.seek(SeekFrom::Start(size.saturating_sub(64 * 1024))).ok()?;
        let mut b = vec![];
        f.read_to_end(&mut b).ok()?;
        let text = String::from_utf8_lossy(&b).into_owned();
        let all: Vec<&str> = text.lines().collect();
        Some(all[all.len().saturating_sub(lines)..].iter().map(|l| (*l).to_owned()).collect())
    };
    if run_id(id) { read().unwrap_or_default() } else { vec![] }
}

/// The folder deploy.sh writes to; None on a clinic's own PC or in a test.
fn status_dir() -> Option<PathBuf> {
    std::env::var("DEPLOY_STATUS").ok().filter(|d| !d.is_empty()).map(PathBuf::from)
}

/// deploy-setup.sh leaves `settings`.
fn ready() -> Option<PathBuf> {
    status_dir().filter(|d| d.join("settings").exists())
}

fn request(s: &AppState) -> PathBuf {
    super::operations::data(s).join("deploy-request")
}

fn text(dir: &Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap_or_default()
}

/// The releases still on the server, except the live one, newest first.
fn releases() -> Vec<String> {
    let Some(live) = super::operations::release_dir() else { return vec![] };
    let mut v: Vec<_> = live
        .parent()
        .and_then(|p| std::fs::read_dir(p).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path() != live)
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.file_name().into_string().ok()?)))
        .collect();
    v.sort_by(|a, b| b.cmp(a));
    v.into_iter().map(|(_, name)| name).collect()
}

async fn show(State(s): State<AppState>, _a: PlatformAuth) -> ApiResult<Json<Value>> {
    let live = super::operations::version();
    let Some(dir) = ready() else { return Ok(Json(json!({"data": {"set_up": false, "live": live}}))) };
    let run = run_of(&text(&dir, "status"));
    let log = run.as_ref().map(|r| tail(&dir, &r.id, 60)).unwrap_or_default();
    Ok(Json(json!({"data": {
        "set_up": true,
        "live": live,
        "started": super::operations::started_at(),
        "waiting": request(&s).exists(),
        "run": run,
        "log": log,
        "github": github_of(&text(&dir, "github")),
        "releases": releases(),
        "history": history_of(&text(&dir, "history.log")),
    }})))
}

/// Leave one request for deploy.sh, written whole and then renamed.
async fn ask(s: &AppState, a: &PlatformAuth, action: &str, what: &str) -> ApiResult<Json<Value>> {
    let dir = ready().ok_or_else(|| ApiError::invalid("Deployment is not set up on this server"))?;
    let at = request(s);
    if at.exists() || run_of(&text(&dir, "status")).is_some_and(|r| r.state == "running") {
        return Err(StoreError::Conflict("A deployment is running now".into()).into());
    }
    let by: String = a.admin.name.chars().filter(|c| !c.is_control()).take(80).collect();
    let part = at.with_extension("part");
    std::fs::write(&part, format!("{action}\n{what}\n{by}\n")).and_then(|()| std::fs::rename(&part, &at)).map_err(|e| {
        tracing::error!(error = %e, "deployment not asked for");
        ApiError::invalid("The deployment could not be started. See Logs.")
    })?;
    Ok(Json(json!({"data": true})))
}

async fn check(State(s): State<AppState>, a: PlatformAuth) -> ApiResult<Json<Value>> {
    ask(&s, &a, "check", "").await
}

#[derive(Deserialize)]
struct Start {
    /// A branch, tag or commit; empty = the newest on the usual branch.
    #[serde(default)]
    version: String,
}

async fn start(State(s): State<AppState>, a: PlatformAuth, Json(b): Json<Start>) -> ApiResult<Json<Value>> {
    let v = b.version.trim();
    if !v.is_empty() && !plain_name(v) {
        return Err(ApiError::invalid("Choose a version from the list"));
    }
    let r = ask(&s, &a, "update", v).await?;
    platform::audit(s.tenants.control(), Some(&a.admin.id), "deploy.start", None, if v.is_empty() { "Newest version" } else { v }).await?;
    Ok(r)
}

#[derive(Deserialize)]
struct Back {
    release: String,
}

async fn back(State(s): State<AppState>, a: PlatformAuth, Json(b): Json<Back>) -> ApiResult<Json<Value>> {
    if ready().is_some() && !releases().contains(&b.release) {
        return Err(ApiError::invalid("That version is not on the server any more"));
    }
    let r = ask(&s, &a, "back", &b.release).await?;
    platform::audit(s.tenants.control(), Some(&a.admin.id), "deploy.back", None, &b.release).await?;
    Ok(r)
}

#[derive(Deserialize)]
struct Which {
    #[serde(default)]
    id: String,
}

async fn log(State(_): State<AppState>, _a: PlatformAuth, Query(w): Query<Which>) -> ApiResult<Json<Value>> {
    let lines = ready().map(|d| tail(&d, &w.id, 400)).unwrap_or_default();
    Ok(Json(json!({"data": lines})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_deploy_sh_writes() {
        let r = run_of("id=20261226-061500\naction=update\nstate=running\nby=Asha\nto=20261226-061500-9375fcc\nsubject=Fix a=b\nstarted=10\nended=0\nerror=\nstep=code done 10 12\nstep=build running 12 0\n").unwrap();
        assert_eq!((r.subject.as_str(), r.started, r.steps.len()), ("Fix a=b", 10_000, 2));
        assert_eq!((r.steps[1].key.as_str(), r.steps[1].state.as_str()), ("build", "running"));
        assert_eq!(run_of(""), None);

        let g = github_of(
            "checked=5\nbranch=main\nhead=9375fccaaaa\nknown=1\nnew=2\nmigration=tenant_0043_x\ncommit=49f5011887385c 7 Redesign the layouts\ntag=v2.0.0\n",
        )
        .unwrap();
        assert_eq!((g.head.as_str(), g.new, g.known), ("9375fcc", 2, true));
        assert_eq!(g.commits, vec![Commit { sha: "49f5011".into(), at: 7000, subject: "Redesign the layouts".into() }]);

        let h = history_of("1\tupdate\tok\ta\tb\tAsha\t1\t2\t\n2\tback\tfailed\tb\ta\tAsha\t3\t4\tNo\nbroken\n");
        assert_eq!(h.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["2", "1"]);
    }

    #[test]
    fn only_plain_names() {
        assert!(["main", "v2.0.0", "feat/ui-layout", "manual-2026-12-25-70b46d0"].iter().all(|s| plain_name(s)));
        assert!(!["", "-x", "a b", "a\nb", "../x", "a..b", "$(id)"].iter().any(|s| plain_name(s)));
        assert!(run_id("20261226-061500") && !run_id("../../../etc/x") && !run_id("20261226x061500"));
    }
}
