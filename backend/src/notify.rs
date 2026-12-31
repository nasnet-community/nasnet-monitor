//! Tells NASNET Panel about problems through the panel's plugin API. The panel
//! passes its address and a token to the containers of plugins it installs;
//! without them this stays off.

use std::time::Duration;

use serde_json::json;

const REQUEST_LIMIT: Duration = Duration::from_secs(10);
/// Failed checks in a row before the dish counts as unreachable. Rides out a
/// dish reboot's first moments and single lost requests.
const FAILURES_BEFORE_ALERT: u32 = 3;

/// The panel's plugin API, as the panel describes it in the environment.
#[derive(Clone)]
pub struct PanelClient {
    endpoint: String,
    token: String,
}

/// The code names the text, which the panel has in every language.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Alert {
    pub code: &'static str,
    pub severity: &'static str,
}

impl PanelClient {
    pub fn new(url: &str, token: &str) -> Option<Self> {
        let url = url.trim().trim_end_matches('/');
        let token = token.trim();
        if url.is_empty() || token.is_empty() {
            return None;
        }
        Some(Self {
            endpoint: format!("{url}/api/plugin-api/notifications"),
            token: token.to_string(),
        })
    }

    async fn send(&self, key: &'static str, alert: Option<Alert>) -> Result<(), String> {
        let client = self.clone();
        // ureq is a blocking client; run it off the async runtime.
        tokio::task::spawn_blocking(move || client.send_blocking(key, alert))
            .await
            .map_err(|e| e.to_string())?
    }

    fn send_blocking(&self, key: &str, alert: Option<Alert>) -> Result<(), String> {
        let agent = ureq::AgentBuilder::new().timeout(REQUEST_LIMIT).build();
        let auth = format!("Bearer {}", self.token);
        let result = match alert {
            Some(alert) => agent
                .post(&self.endpoint)
                .set("Authorization", &auth)
                .send_json(json!({
                    "key": key,
                    "severity": alert.severity,
                    "code": alert.code,
                })),
            None => agent
                .delete(&format!("{}/{key}", self.endpoint))
                .set("Authorization", &auth)
                .call(),
        };
        // ureq's own message for a refused request names the URL and status, not the token.
        result.map(drop).map_err(|e| e.to_string())
    }
}

/// One notification in the panel, which is there while there is an alert.
pub struct Notice {
    key: &'static str,
    /// What the panel was last told. `None` at first, so that an alert left
    /// open by an earlier run is resolved.
    told: Option<Option<Alert>>,
}

impl Notice {
    pub fn new(key: &'static str) -> Self {
        Self { key, told: None }
    }

    /// Tells the panel if this is news to it. Call it at every check: what
    /// could not be delivered is sent again.
    pub async fn tell(&mut self, panel: &PanelClient, alert: Option<Alert>) {
        if self.told == Some(alert) {
            return;
        }
        match panel.send(self.key, alert).await {
            Ok(()) => self.told = Some(alert),
            Err(err) => eprintln!("panel notification failed, will retry: {err}"),
        }
    }
}

/// Decides whether the dish has stopped answering.
#[derive(Default)]
pub struct DishWatch {
    /// Set once the dish answers, so a router without a Starlink dish never
    /// gets an alert.
    seen: bool,
    failures: u32,
}

impl DishWatch {
    pub const KEY: &str = "starlink-unreachable";
    const ALERT: Alert = Alert {
        code: "dish-unreachable",
        severity: "warning",
    };

    /// Takes one check's result and returns the alert there should be, or
    /// `None` while that is not certain.
    pub fn check(&mut self, reachable: bool) -> Option<Option<Alert>> {
        if reachable {
            self.seen = true;
            self.failures = 0;
            return Some(None);
        }
        self.failures = self.failures.saturating_add(1);
        (self.seen && self.failures >= FAILURES_BEFORE_ALERT).then_some(Some(Self::ALERT))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::{Request, State};
    use axum::http::StatusCode;
    use axum::Router;
    use http_body_util::BodyExt;
    use std::sync::{Arc, Mutex};

    fn checks(watch: &mut DishWatch, results: &[bool]) -> Vec<Option<Option<Alert>>> {
        results.iter().map(|&r| watch.check(r)).collect()
    }

    #[test]
    fn stays_silent_without_a_dish() {
        let mut watch = DishWatch::default();
        assert_eq!(checks(&mut watch, &[false; 10]), vec![None; 10]);
    }

    #[test]
    fn alerts_after_repeated_failures_and_resolves() {
        let mut watch = DishWatch::default();
        assert_eq!(
            checks(&mut watch, &[true, false, false, false, false, true]),
            vec![
                Some(None),
                None,
                None,
                Some(Some(DishWatch::ALERT)),
                Some(Some(DishWatch::ALERT)),
                Some(None),
            ]
        );
    }

    #[test]
    fn a_short_gap_is_not_an_alert() {
        let mut watch = DishWatch::default();
        assert_eq!(
            checks(&mut watch, &[true, false, false, true, false, false]),
            vec![Some(None), None, None, Some(None), None, None]
        );
    }

    #[test]
    fn is_off_without_the_panels_environment() {
        assert!(PanelClient::new("", "token").is_none());
        assert!(PanelClient::new("http://192.168.50.2", " ").is_none());
    }

    /// Method, path, authorization and body.
    type Seen = (String, String, String, String);

    /// A panel that records requests and refuses the first `refuse` of them.
    #[derive(Clone, Default)]
    struct FakePanel {
        seen: Arc<Mutex<Vec<Seen>>>,
        refuse: Arc<Mutex<u32>>,
    }

    impl FakePanel {
        async fn start(&self) -> PanelClient {
            async fn record(State(panel): State<FakePanel>, req: Request) -> StatusCode {
                let (parts, body) = req.into_parts();
                let auth = parts.headers["authorization"].to_str().unwrap().to_string();
                let body = body.collect().await.unwrap().to_bytes();
                panel.seen.lock().unwrap().push((
                    parts.method.to_string(),
                    parts.uri.path().to_string(),
                    auth,
                    String::from_utf8(body.to_vec()).unwrap(),
                ));
                let mut refuse = panel.refuse.lock().unwrap();
                if *refuse > 0 {
                    *refuse -= 1;
                    return StatusCode::SERVICE_UNAVAILABLE;
                }
                StatusCode::OK
            }
            let app = Router::new().fallback(record).with_state(self.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            PanelClient::new(&url, "secret").unwrap()
        }

        fn methods(&self) -> Vec<String> {
            let seen = self.seen.lock().unwrap();
            seen.iter().map(|request| request.0.clone()).collect()
        }
    }

    #[tokio::test]
    async fn sends_what_the_panel_expects() {
        let fake = FakePanel::default();
        let panel = fake.start().await;
        let mut notice = Notice::new(DishWatch::KEY);
        notice.tell(&panel, Some(DishWatch::ALERT)).await;
        notice.tell(&panel, None).await;

        let seen = fake.seen.lock().unwrap();
        assert_eq!(seen[0].0, "POST");
        assert_eq!(seen[0].1, "/api/plugin-api/notifications");
        assert_eq!(seen[0].2, "Bearer secret");
        let body: serde_json::Value = serde_json::from_str(&seen[0].3).unwrap();
        assert_eq!(body["key"], "starlink-unreachable");
        assert_eq!(body["severity"], "warning");
        assert_eq!(body["code"], "dish-unreachable");
        assert_eq!(seen[1].0, "DELETE");
        assert_eq!(
            seen[1].1,
            "/api/plugin-api/notifications/starlink-unreachable"
        );
    }

    #[tokio::test]
    async fn tells_the_panel_only_what_changed() {
        let fake = FakePanel::default();
        let panel = fake.start().await;
        let mut notice = Notice::new("key");
        let raised = Alert {
            severity: "critical",
            ..DishWatch::ALERT
        };
        // Starting without an alert resolves one left open by an earlier run.
        for alert in [None, None, Some(DishWatch::ALERT), Some(DishWatch::ALERT)] {
            notice.tell(&panel, alert).await;
        }
        assert_eq!(fake.methods(), ["DELETE", "POST"]);
        notice.tell(&panel, Some(raised)).await;
        notice.tell(&panel, None).await;
        assert_eq!(fake.methods(), ["DELETE", "POST", "POST", "DELETE"]);
    }

    #[tokio::test]
    async fn retries_until_the_panel_has_it() {
        let fake = FakePanel::default();
        *fake.refuse.lock().unwrap() = 2;
        let panel = fake.start().await;
        let mut notice = Notice::new("key");
        for _ in 0..5 {
            notice.tell(&panel, Some(DishWatch::ALERT)).await;
        }
        assert_eq!(fake.methods().len(), 3);
    }
}
