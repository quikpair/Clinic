//! How the web app's files are sent: compressed, and kept by the browser only when their name changes with the version.

mod common;

use common::Web;

const WASM: &str = "clinicflow-clinic-ui-0a1b_bg.wasm";

#[tokio::test]
async fn app_files_are_compressed_and_kept() {
    let web = Web::start("web-app", "clinic").await;
    let ui = web.dir.join("ui");
    std::fs::create_dir_all(&ui).unwrap();
    for (name, text) in [("index.html", "page"), ("sw.js", "worker"), (WASM, "plain")] {
        std::fs::write(ui.join(name), text).unwrap();
    }
    std::fs::write(ui.join(format!("{WASM}.gz")), "gzip").unwrap();
    std::fs::write(ui.join(format!("{WASM}.br")), "brotli").unwrap();

    // Path, what the browser accepts -> what it gets: body, encoding, kept or not.
    let wasm = format!("/{WASM}");
    for (path, accept, body, encoding, kept) in [
        (wasm.as_str(), "gzip, br", "brotli", "br", true),
        (&wasm, "gzip", "gzip", "gzip", true),
        (&wasm, "identity", "plain", "", true),
        ("/", "gzip, br", "page", "", false),
        ("/sw.js", "gzip, br", "worker", "", false),
        ("/patients", "gzip, br", "page", "", false),
        ("/clinicflow-clinic-ui-old_bg.wasm", "gzip, br", "page", "", false),
    ] {
        let r = web.http.get(format!("{}{path}", web.at)).header("accept-encoding", accept).send().await.unwrap();
        let header = |n: &str| r.headers().get(n).map(|v| v.to_str().unwrap().to_owned()).unwrap_or_default();
        assert_eq!(r.status(), 200, "{path}");
        assert_eq!(header("content-encoding"), encoding, "{path} {accept}");
        assert_eq!(header("cache-control").contains("immutable"), kept, "{path} {accept}");
        if path == wasm {
            assert_eq!(header("content-type"), "application/wasm");
            let vary = r.headers().get_all("vary").iter().any(|v| v.to_str().unwrap().contains("accept-encoding"));
            assert!(vary, "{accept}: caches must keep the copies apart");
        }
        assert_eq!(r.text().await.unwrap(), body, "{path} {accept}");
    }
}
