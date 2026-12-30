//! A server with the demo clinic, talked to over HTTP.

#![allow(dead_code)]

use clinicflow_api::{AppState, router};
use clinicflow_notify::config::Config;
use clinicflow_notify::graph::FakeGraph;
use clinicflow_notify::pay::{FakeGateway, Payments};
use clinicflow_notify::whatsapp::WhatsApp;
use clinicflow_store::repo::demo;
use clinicflow_store::{Db, Sealer, Tenants};
use serde_json::{Value, json};
use std::sync::Arc;

pub struct Web {
    pub http: reqwest::Client,
    pub at: String,
    pub db: Db,
    pub dir: std::path::PathBuf,
    pub graph: Arc<FakeGraph>,
    pub tenants: Tenants,
    pub whatsapp: WhatsApp,
    pub payments: Payments,
}

impl Web {
    pub async fn start(name: &str, modules: &str) -> Web {
        Web::start_with(name, modules, None).await
    }

    /// With a stand-in for Quikpair at this address.
    pub async fn start_with(name: &str, modules: &str, quikpair: Option<String>) -> Web {
        Web::build(name, modules, quikpair, false).await
    }

    /// As the desktop app on a clinic PC.
    pub async fn start_pc(name: &str, modules: &str) -> Web {
        Web::build(name, modules, None, true).await
    }

    async fn build(name: &str, modules: &str, quikpair: Option<String>, pc: bool) -> Web {
        let dir = std::env::temp_dir().join(format!("cf-{name}-{}", clinicflow_domain::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let control = Db::connect(&clinicflow_store::testing::database_url(&dir, "control").await.unwrap(), "test").await.unwrap();
        control.migrate_control().await.unwrap();
        let tenants = Tenants::new(control, Sealer::from_base64(&Sealer::generate_base64()).unwrap());
        let url = clinicflow_store::testing::database_url(&dir, "t").await.unwrap();
        let t = tenants.create("demo", "Demo", &url, modules, 2).await.unwrap();
        let db = tenants.db(&t).await.unwrap();
        demo::seed(&db).await.unwrap();
        let graph = Arc::new(FakeGraph::default());
        let payments = Payments::new(Arc::new(FakeGateway::default()), tenants.clone(), None);
        let public = quikpair.as_ref().map(|_| "https://clinic.example".to_owned());
        let cfg = Config { quikpair_url: quikpair, ..Config::fake() };
        let whatsapp = WhatsApp::new(cfg, graph.clone(), tenants.clone()).with_payments(payments.clone()).with_reach(None, None, public);
        let app = router(AppState {
            tenants: tenants.clone(),
            whatsapp: whatsapp.clone(),
            payments: payments.clone(),
            abdm: clinicflow_abdm::Abdm::new(Arc::new(clinicflow_abdm::Fake::default()), tenants.clone()),
            max_discount_pct: 20,
            ui_dir: Some(dir.join("ui")),
            first_run_setup: pc,
            files_dir: dir.join("files"),
            links: Default::default(),
            tickets: Default::default(),
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        Web { http: reqwest::Client::new(), at, db, dir, graph, tenants, whatsapp, payments }
    }

    pub async fn sign_in(&self, email: &str, password: &str) -> String {
        let v = self.call("", "/auth/login", Some(json!({"clinic": "demo", "email": email, "password": password}))).await.1;
        v["token"].as_str().unwrap_or_else(|| panic!("{v}")).to_owned()
    }

    pub async fn call(&self, token: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let url = format!("{}/api{path}", self.at);
        let r = match body {
            Some(b) => self.http.post(url).json(&b),
            None => self.http.get(url),
        };
        let r = r.bearer_auth(token).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    /// A call that must work; its data.
    pub async fn data(&self, token: &str, path: &str, body: Option<Value>) -> Value {
        let (code, v) = self.call(token, path, body).await;
        assert_eq!(code, 200, "{path}: {v}");
        v["data"].clone()
    }
}
