//! Public download page (no login), as in the Billing app: the newest Windows and Mac installers from the public
//! releases repository (`RELEASES_REPO`, default thamjeedpbr/Clinic-Flow-Release), how to install, and what changed.
//!
//! - `/download` the page, the visitor's own system first
//! - `/download/windows`, `/download/mac`, `/download/mac-intel`, `/download/android` always give the newest file
//! - `/download/latest` the same as JSON
//!
//! GitHub allows 60 anonymous API calls an hour, so the answer is kept for five minutes; when the API refuses, the
//! update feed on the release (`latest.json`) says the version and which installers there are.

use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fmt::Write;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new().route("/download", get(page)).route("/download/latest", get(latest_json)).route("/download/{os}", get(file))
}

#[derive(Clone, Debug, PartialEq)]
struct File {
    url: String,
    /// Not known when only the update feed could be read.
    size: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Release {
    version: String,
    date: String,
    notes: String,
    windows: Option<File>,
    mac: Option<File>,
    mac_intel: Option<File>,
    android: Option<File>,
    /// Installed apps update themselves (the release carries signed update files).
    updates: bool,
}

impl Release {
    fn file(&self, os: &str) -> Option<&File> {
        match os {
            "windows" => self.windows.as_ref(),
            "mac" => self.mac.as_ref(),
            "mac-intel" => self.mac_intel.as_ref(),
            "android" => self.android.as_ref(),
            _ => None,
        }
    }
}

fn repo() -> String {
    std::env::var("RELEASES_REPO").ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "thamjeedpbr/Clinic-Flow-Release".into())
}

fn releases_page() -> String {
    format!("https://github.com/{}/releases", repo())
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    published_at: Option<String>,
    body: Option<String>,
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    size: u64,
    browser_download_url: String,
}

fn from_api(r: GhRelease) -> Release {
    let file = |end: &str| r.assets.iter().find(|a| a.name.ends_with(end)).map(|a| File { url: a.browser_download_url.clone(), size: Some(a.size) });
    Release {
        windows: file(".exe"),
        mac: file("-mac-arm64.dmg"),
        mac_intel: file("-mac-x64.dmg"),
        android: file(".apk"),
        updates: r.assets.iter().any(|a| a.name.ends_with(".sig")),
        version: r.tag_name.trim_start_matches('v').to_owned(),
        date: r.published_at.unwrap_or_default(),
        notes: r.body.unwrap_or_default().trim().to_owned(),
    }
}

/// The updater's `latest.json`: it names the update files, and each Mac installer sits next to its update file.
fn from_feed(feed: &Value) -> Option<Release> {
    let version = feed["version"].as_str()?.to_owned();
    let at = |platform: &str| feed["platforms"][platform]["url"].as_str().map(|u| File { url: u.replace(".app.tar.gz", ".dmg"), size: None });
    let r = Release {
        windows: at("windows-x86_64"),
        mac: at("darwin-aarch64"),
        mac_intel: at("darwin-x86_64"),
        date: feed["pub_date"].as_str().unwrap_or_default().to_owned(),
        updates: true,
        version,
        ..Release::default()
    };
    (r.windows.is_some() || r.mac.is_some() || r.mac_intel.is_some()).then_some(r)
}

async fn fetch() -> Option<Release> {
    static HTTP: LazyLock<reqwest::Client> =
        LazyLock::new(|| reqwest::Client::builder().user_agent("clinicflow-server").timeout(Duration::from_secs(6)).build().unwrap_or_default());
    async fn get<T: serde::de::DeserializeOwned>(url: String) -> Option<T> {
        HTTP.get(url).send().await.ok()?.error_for_status().ok()?.json().await.ok()
    }
    let repo = repo();
    if let Some(r) = get::<GhRelease>(format!("https://api.github.com/repos/{repo}/releases/latest")).await {
        return Some(from_api(r));
    }
    from_feed(&get::<Value>(format!("https://github.com/{repo}/releases/latest/download/latest.json")).await?)
}

/// The newest release, asked for at most every five minutes (every 30 seconds while GitHub does not answer; the last
/// known release is shown meanwhile). One question at a time: other visitors wait for the same answer.
async fn latest() -> Option<Release> {
    static KEPT: Mutex<Option<(Instant, Option<Release>)>> = Mutex::const_new(None);
    let mut kept = KEPT.lock().await;
    if let Some((until, release)) = &*kept
        && Instant::now() < *until
    {
        return release.clone();
    }
    let fresh = fetch().await;
    let keep = Duration::from_secs(if fresh.is_some() { 300 } else { 30 });
    let release = fresh.or_else(|| kept.take().and_then(|(_, r)| r));
    *kept = Some((Instant::now() + keep, release.clone()));
    release
}

async fn file(Path(os): Path<String>) -> Response {
    if !["windows", "mac", "mac-intel", "android"].contains(&os.as_str()) {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }
    let url = latest().await.and_then(|r| r.file(&os).map(|f| f.url.clone())).unwrap_or_else(releases_page);
    ([(header::CACHE_CONTROL, "no-store")], Redirect::temporary(&url)).into_response()
}

async fn latest_json() -> Response {
    let Some(r) = latest().await else {
        return (StatusCode::SERVICE_UNAVAILABLE, [(header::CACHE_CONTROL, "no-store")], Json(json!({"version": null}))).into_response();
    };
    let url = |os: &str| r.file(os).map(|f| f.url.clone());
    let body = json!({
        "version": r.version, "date": r.date, "notes": r.notes,
        "windows": url("windows"), "mac": url("mac"), "mac_intel": url("mac-intel"), "android": url("android"),
    });
    ([(header::CACHE_CONTROL, "public, max-age=300")], Json(body)).into_response()
}

async fn page(headers: HeaderMap) -> Response {
    let agent = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default();
    ([(header::CACHE_CONTROL, "no-store")], Html(render(latest().await.as_ref(), agent))).into_response()
}

pub(super) fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// 2026-12-23T04:10:00Z → 23 Dec 2026
fn day(iso: &str) -> Option<String> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mut parts = iso.get(..10)?.split('-').map(|p| p.parse::<usize>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    Some(format!("{d} {} {y}", MONTHS.get(m.checked_sub(1)?)?))
}

struct Card {
    name: &'static str,
    note: &'static str,
    /// Short link and button text.
    links: &'static [(&'static str, &'static str)],
    steps: &'static [&'static str],
}

const WINDOWS: Card = Card {
    name: "Windows",
    note: "Windows 10 or 11, 64-bit",
    links: &[("windows", "Download for Windows")],
    steps: &[
        "Open the downloaded setup file.",
        "If Windows says <i>Windows protected your PC</i>, choose <b>More info</b>, then <b>Run anyway</b>.",
        "Follow the steps, then open ClinicFlow from the Start menu.",
    ],
};

const MAC: Card = Card {
    name: "Mac",
    note: "macOS 11 or later. Not sure which chip? Apple menu › About This Mac",
    links: &[("mac", "Apple chip (M1 or later)"), ("mac-intel", "Intel chip")],
    steps: &[
        "Open the downloaded file and drag ClinicFlow into Applications.",
        "Open ClinicFlow. If the Mac blocks it the first time, go to <b>System Settings › Privacy &amp; Security</b> and choose <b>Open Anyway</b>.",
    ],
};

const ANDROID: Card = Card {
    name: "Android",
    note: "Phones and tablets",
    links: &[("android", "Download for Android")],
    steps: &[
        "Open the download on the phone or tablet.",
        "If Android asks, allow <b>Install unknown apps</b>, then tap <b>Install</b>.",
        "Open ClinicFlow and sign in.",
    ],
};

fn render(release: Option<&Release>, agent: &str) -> String {
    let phone = ["iPhone", "iPad", "Android"].iter().any(|p| agent.contains(p));
    let mut cards = vec![WINDOWS, MAC];
    if agent.contains("Macintosh") {
        cards.reverse();
    }
    // The Android card appears by itself once a release carries the app.
    if release.is_some_and(|r| r.android.is_some()) {
        cards.insert(if agent.contains("Android") { 0 } else { 2 }, ANDROID);
    }

    let mut body = String::new();
    match release {
        None => {
            let _ = write!(
                body,
                r#"<p class="note">The download could not be loaded right now. Every version is on <a href="{}">the releases page</a>.</p>"#,
                escape(&releases_page())
            );
        }
        Some(r) => {
            let date = day(&r.date).map(|d| format!(", released {d}")).unwrap_or_default();
            let _ = write!(body, r#"<p class="muted">Version <b>{}</b>{date}</p><div class="cards">"#, escape(&r.version));
            for (i, c) in cards.iter().enumerate() {
                let own = if i == 0 && !phone { " own" } else { "" };
                let _ = write!(body, r#"<section class="card{own}"><h2>{}</h2><p class="muted">{}</p>"#, c.name, c.note);
                for (n, (key, label)) in c.links.iter().enumerate() {
                    match r.file(key) {
                        Some(f) => {
                            let size = f.size.map(|s| format!(" <small>{} MB</small>", s.div_ceil(1024 * 1024))).unwrap_or_default();
                            let second = if n > 0 { " second" } else { "" };
                            let _ = write!(body, r#"<a class="btn{second}" href="/download/{key}">{label}{size}</a>"#);
                        }
                        None => {
                            let _ = write!(body, r#"<p class="missing">{label}: not in this version yet</p>"#);
                        }
                    }
                }
                body.push_str("<ol>");
                for s in c.steps {
                    let _ = write!(body, "<li>{s}</li>");
                }
                body.push_str("</ol></section>");
            }
            body.push_str("</div>");
            body.push_str(if r.updates {
                r#"<p><b>Updates:</b> on a computer, ClinicFlow downloads new versions by itself and installs them when you close it.</p>"#
            } else {
                r#"<p><b>Updates:</b> download the new version here and install it over the old one. Your data stays.</p>"#
            });
            if r.android.is_some() {
                body.push_str("<p>On Android, download the new version here and install it over the old one.</p>");
            }
            if !r.notes.is_empty() {
                let _ = write!(body, "<details><summary>What changed in {}</summary><pre>{}</pre></details>", escape(&r.version), escape(&r.notes));
            }
        }
    }
    let has_app = agent.contains("Android") && release.is_some_and(|r| r.android.is_some());
    let phone_note = if phone && !has_app {
        r#"<p class="note">On this phone or tablet, <a href="/">open ClinicFlow in the browser</a>. The Windows and Mac apps are for computers.</p>"#
    } else {
        ""
    };
    let releases = escape(&releases_page());
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="theme-color" content="{BRAND}">
<title>Download ClinicFlow</title>
<meta name="description" content="ClinicFlow for Windows, Mac and Android">
<link rel="icon" type="image/svg+xml" href="/clinicflow-mark.svg">
<style>{STYLE}</style>
</head>
<body>
<main>
<a class="brand" href="/"><img src="/clinicflow-mark.svg" alt="" width="36" height="36">ClinicFlow</a>
<h1>Download ClinicFlow</h1>
<p>On the clinic's computers it keeps working when the internet is down.</p>
{phone_note}{body}
<p><b>First start on a computer:</b> choose <b>Set up this clinic</b> and follow the steps. To use an online account, <a href="/">open ClinicFlow in the browser</a>.</p>
<p><a href="{releases}">All versions</a></p>
</main>
</body>
</html>"#
    )
}

pub(super) const BRAND: &str = "#134F80";

pub(super) const STYLE: &str = r#"
*{box-sizing:border-box}
body{margin:0;background:#F4F7FA;color:#17242F;font:16px/1.5 "Atkinson Hyperlegible",system-ui,sans-serif}
main{max-width:860px;margin:0 auto;padding:24px 16px 48px}
.brand{display:inline-flex;align-items:center;gap:10px;color:inherit;font-size:20px;font-weight:700;text-decoration:none}
h1{margin:28px 0 4px;font-size:30px;line-height:1.2}
h2{margin:0;font-size:20px}
p{margin:8px 0}
a{color:#134F80}
.muted{color:#526373}
.note{background:#E4EFF8;border-radius:10px;padding:12px 14px}
.cards{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(100%,300px),1fr));gap:16px;margin:20px 0}
.card{display:flex;flex-direction:column;gap:10px;background:#fff;border:1px solid #D5DEE6;border-radius:14px;padding:20px}
.card.own{border-color:#134F80;box-shadow:0 0 0 1px #134F80}
.card p{margin:0}
.btn{display:flex;align-items:center;justify-content:center;gap:8px;min-height:48px;padding:8px 16px;border:1px solid #134F80;border-radius:10px;background:#134F80;color:#fff;font-weight:700;text-align:center;text-decoration:none}
.btn:hover{background:#0E3E66}
.btn.second{background:#fff;color:#134F80}
.btn.second:hover{background:#E4EFF8}
.btn small{font-weight:400}
a:focus-visible,summary:focus-visible{outline:3px solid #F2A900;outline-offset:2px}
.missing{color:#526373}
ol{margin:4px 0 0;padding-left:22px}
li+li{margin-top:6px}
summary{cursor:pointer;font-weight:700;padding:8px 0}
pre{margin:4px 0;white-space:pre-wrap;overflow-wrap:anywhere;font:inherit;color:#526373}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str) -> Value {
        json!({"name": name, "size": 60_000_000, "browser_download_url": format!("https://github.com/o/r/releases/download/v2.0.1/{name}")})
    }

    fn release() -> Release {
        // Same names and order as desktop-release.yml publishes (GitHub sorts them by name).
        let names = [
            "ClinicFlow-2.0.1-mac-arm64.app.tar.gz",
            "ClinicFlow-2.0.1-mac-arm64.app.tar.gz.sig",
            "ClinicFlow-2.0.1-mac-arm64.dmg",
            "ClinicFlow-2.0.1-mac-x64.dmg",
            "ClinicFlow-Setup-2.0.1.exe",
            "ClinicFlow-Setup-2.0.1.exe.sig",
            "latest.json",
        ];
        let assets: Vec<_> = names.into_iter().map(asset).collect();
        let r = json!({"tag_name": "v2.0.1", "published_at": "2026-12-23T04:10:00Z", "body": "Faster <b>billing</b>", "assets": assets});
        from_api(serde_json::from_value(r).unwrap())
    }

    #[test]
    fn picks_the_installers_not_the_update_files() {
        let r = release();
        let name = |os: &str| r.file(os).map(|f| f.url.rsplit('/').next().unwrap().to_owned());
        assert_eq!(r.version, "2.0.1");
        assert_eq!(name("windows").as_deref(), Some("ClinicFlow-Setup-2.0.1.exe"));
        assert_eq!(name("mac").as_deref(), Some("ClinicFlow-2.0.1-mac-arm64.dmg"));
        assert_eq!(name("mac-intel").as_deref(), Some("ClinicFlow-2.0.1-mac-x64.dmg"));
        assert_eq!(name("android"), None);
        assert!(r.updates);
    }

    #[test]
    fn update_feed_gives_the_installers_too() {
        let base = "https://github.com/o/r/releases/download/v2.0.1";
        let feed = json!({"version": "2.0.1", "pub_date": "2026-12-23T04:10:00Z", "platforms": {
            "windows-x86_64": {"url": format!("{base}/ClinicFlow-Setup-2.0.1.exe")},
            "darwin-aarch64": {"url": format!("{base}/ClinicFlow-2.0.1-mac-arm64.app.tar.gz")}}});
        let r = from_feed(&feed).unwrap();
        assert_eq!(r.windows.unwrap().url, format!("{base}/ClinicFlow-Setup-2.0.1.exe"));
        assert_eq!(r.mac.unwrap().url, format!("{base}/ClinicFlow-2.0.1-mac-arm64.dmg"));
        assert!(r.mac_intel.is_none());
        // Without the update key the feed names no files: that is "not known", not "no installers".
        assert!(from_feed(&json!({"version": "2.0.1", "platforms": {}})).is_none());
    }

    #[test]
    fn page_shows_own_system_first_and_escapes_notes() {
        let r = release();
        let windows = render(Some(&r), "Mozilla/5.0 (Windows NT 10.0; Win64; x64)");
        let mac = render(Some(&r), "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)");
        assert!(windows.find("<h2>Windows").unwrap() < windows.find("<h2>Mac").unwrap());
        assert!(mac.find("<h2>Mac").unwrap() < mac.find("<h2>Windows").unwrap());
        assert!(windows.contains("23 Dec 2026") && windows.contains(r#"href="/download/mac-intel""#));
        assert!(windows.contains("Faster &lt;b&gt;billing") && !windows.contains("<h2>Android"));
        let with_app = Release { android: Some(File { url: "https://github.com/o/r/a.apk".into(), size: None }), ..r };
        let phone = render(Some(&with_app), "Mozilla/5.0 (Linux; Android 15; Pixel 9)");
        assert!(phone.find("<h2>Android").unwrap() < phone.find("<h2>Windows").unwrap() && !phone.contains("On this phone or tablet"));
        assert!(render(None, "").contains("could not be loaded"));
        assert_eq!(day("nonsense"), None);
    }
}
