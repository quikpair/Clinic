use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Driver {
    /// Meta Cloud API.
    Meta,
    /// Records calls; for local use and tests.
    Fake,
}

/// Same environment names as today's ClinicFlow, so the existing Meta app carries over.
#[derive(Clone, Debug)]
pub struct Config {
    pub driver: Driver,
    pub graph_url: String,
    pub graph_version: String,
    pub app_id: Option<String>,
    pub app_secret: Option<String>,
    pub verify_token: Option<String>,
    pub embedded_signup_config_id: Option<String>,
    pub webhook_override_url: Option<String>,
    pub coexistence_pause_hours: i64,
    /// Quikpair's API; none on a server in test mode, unless given.
    pub quikpair_url: Option<String>,
}

impl Config {
    pub fn from_env() -> Config {
        let get = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let meta = get("WHATSAPP_DRIVER").as_deref() == Some("meta");
        Config {
            driver: if get("WHATSAPP_DRIVER").as_deref() == Some("meta") { Driver::Meta } else { Driver::Fake },
            graph_url: get("WHATSAPP_GRAPH_URL").unwrap_or_else(|| "https://graph.facebook.com".into()),
            graph_version: get("WHATSAPP_GRAPH_VERSION").unwrap_or_else(|| "v21.0".into()),
            app_id: get("WHATSAPP_APP_ID"),
            app_secret: get("WHATSAPP_APP_SECRET"),
            verify_token: get("WHATSAPP_VERIFY_TOKEN"),
            embedded_signup_config_id: get("WHATSAPP_EMBEDDED_SIGNUP_CONFIG_ID"),
            webhook_override_url: get("WHATSAPP_WEBHOOK_OVERRIDE_URL"),
            coexistence_pause_hours: get("WHATSAPP_COEXISTENCE_PAUSE_HOURS").and_then(|v| v.parse().ok()).unwrap_or(4),
            quikpair_url: get("QUIKPAIR_WHATSAPP_API_URL").or_else(|| meta.then(|| "https://backend.quikpair.com/api/v1/whatsapp".into())),
        }
    }

    pub fn fake() -> Config {
        Config {
            driver: Driver::Fake,
            graph_url: "http://fake".into(),
            graph_version: "v21.0".into(),
            app_id: Some("fake-app".into()),
            app_secret: Some("fake-secret".into()),
            verify_token: Some("fake-verify".into()),
            embedded_signup_config_id: Some("fake-config".into()),
            webhook_override_url: None,
            coexistence_pause_hours: 4,
            quikpair_url: None,
        }
    }

    /// Embedded Signup can open (the browser needs the app id and configuration id; the server needs the secret).
    pub fn ready(&self) -> bool {
        self.driver == Driver::Fake || (self.app_id.is_some() && self.embedded_signup_config_id.is_some() && self.app_secret.is_some())
    }
}
