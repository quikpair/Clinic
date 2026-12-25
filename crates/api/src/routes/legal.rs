//! Public legal pages (no login): `/privacy`, `/terms`, `/data-deletion`. Meta's app settings link to them, so they
//! must stay open and at these addresses. Same wording as today's app (`legal.json`, from its `en.json`); change
//! `UPDATED` whenever the wording changes.

use axum::Router;
use axum::response::Html;
use axum::routing::get;
use serde::Deserialize;
use std::fmt::Write;
use std::sync::LazyLock;

/// The business behind ClinicFlow, exactly as on the GST certificate and in Meta's business verification.
const COMPANY: &str = "ATSCOM Technology Experts LLP";
const EMAIL: &str = "info@quikpair.com";
const UPDATED: &str = "14 November 2026";

#[derive(Deserialize)]
struct Docs {
    privacy: Doc,
    terms: Doc,
    deletion: Doc,
}

#[derive(Deserialize)]
struct Doc {
    title: String,
    intro: String,
    sections: Vec<Section>,
}

#[derive(Deserialize)]
struct Section {
    title: String,
    #[serde(default)]
    body: Vec<String>,
    #[serde(default)]
    items: Vec<Item>,
    #[serde(default)]
    after: Vec<String>,
}

#[derive(Deserialize)]
struct Item {
    term: Option<String>,
    text: String,
}

static DOCS: LazyLock<Docs> = LazyLock::new(|| serde_json::from_str(include_str!("legal.json")).expect("legal.json"));

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/privacy", get(|| async { Html(render("/privacy", &DOCS.privacy)) }))
        .route("/terms", get(|| async { Html(render("/terms", &DOCS.terms)) }))
        .route("/data-deletion", get(|| async { Html(render("/data-deletion", &DOCS.deletion)) }))
}

fn say(s: &str) -> String {
    super::download::escape(&s.replace("{company}", COMPANY).replace("{email}", EMAIL))
}

fn render(path: &str, doc: &Doc) -> String {
    let mut nav = String::new();
    for (to, label) in [("/privacy", "Privacy"), ("/terms", "Terms"), ("/data-deletion", "Data deletion")] {
        let here = if to == path { r#" aria-current="page""# } else { "" };
        let _ = write!(nav, r#"<a href="{to}"{here}>{label}</a>"#);
    }
    let mut body = String::new();
    for s in &doc.sections {
        let _ = write!(body, "<h2>{}</h2>", say(&s.title));
        for p in &s.body {
            let _ = write!(body, "<p>{}</p>", say(p));
        }
        if !s.items.is_empty() {
            body.push_str("<ul>");
            for i in &s.items {
                let term = i.term.as_deref().map(|t| format!("<b>{}:</b> ", say(t))).unwrap_or_default();
                let _ = write!(body, "<li>{term}{}</li>", say(&i.text));
            }
            body.push_str("</ul>");
        }
        for p in &s.after {
            let _ = write!(body, "<p>{}</p>", say(p));
        }
    }
    let (title, intro) = (say(&doc.title), say(&doc.intro));
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="theme-color" content="{brand}">
<title>{title} - ClinicFlow</title>
<link rel="icon" type="image/svg+xml" href="/clinicflow-mark.svg">
<style>{style}{STYLE}</style>
</head>
<body>
<main>
<a class="brand" href="/"><img src="/clinicflow-mark.svg" alt="" width="36" height="36">ClinicFlow</a>
<nav aria-label="Legal">{nav}</nav>
<h1>{title}</h1>
<p class="muted">Last updated {UPDATED}</p>
<p>{intro}</p>
{body}
<section class="card"><h2>Contact us</h2>
<p><b>Company:</b> {COMPANY}, Limited Liability Partnership, registered in India</p>
<p><b>Registered office:</b> House Sy No 89/01, Puliyakuth, Building No. XV111/166, Malappuram, Kerala 679325, India</p>
<p><b>Grievance officer:</b> Email us with the subject "Grievance".</p>
<p><b>Email:</b> <a href="mailto:{EMAIL}">{EMAIL}</a></p>
<p><b>Phone:</b> <a href="tel:+919446088633">+91 94460 88633</a></p>
<p><b>Website:</b> <a href="https://www.quikpair.com">www.quikpair.com</a></p>
</section>
<p class="muted">ClinicFlow is operated by {COMPANY}.</p>
</main>
</body>
</html>"#,
        brand = super::download::BRAND,
        style = super::download::STYLE,
    )
}

const STYLE: &str = r#"
main{max-width:720px;line-height:1.65}
main>h2{margin-top:32px}
nav{display:flex;flex-wrap:wrap;gap:4px;margin-top:20px}
nav a{display:inline-flex;align-items:center;min-height:44px;padding:0 14px;border-radius:10px;text-decoration:none}
nav a[aria-current]{background:#134F80;color:#fff}
li{margin:8px 0}
.card{margin-top:40px;overflow-wrap:anywhere}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_complete() {
        for (path, doc) in [("/privacy", &DOCS.privacy), ("/terms", &DOCS.terms), ("/data-deletion", &DOCS.deletion)] {
            let page = render(path, doc);
            assert!(doc.sections.len() >= 5 && page.contains(COMPANY));
            assert!(page.contains(&format!(r#"<a href="{path}" aria-current="page">"#)));
            assert!(!page.contains("{company}") && !page.contains("{email}"), "{path} has an unfilled place");
        }
    }
}
