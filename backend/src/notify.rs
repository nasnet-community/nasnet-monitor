//! Tells NASNET Panel when the dish stops answering, through the panel's
//! plugin API. The panel passes its address and a token to the containers of
//! plugins it installs; without them this stays off.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use crate::AppState;

const CHECK_INTERVAL: Duration = Duration::from_secs(30);
const REQUEST_LIMIT: Duration = Duration::from_secs(10);
/// Failed checks in a row before the dish counts as unreachable. Rides out a
/// dish reboot's first moments and single lost requests.
const FAILURES_BEFORE_ALERT: u32 = 3;
const DISH_KEY: &str = "starlink-unreachable";
/// Names the text of the alert, which the panel has in every language.
const DISH_CODE: &str = "dish-unreachable";

/// The panel's plugin API, as the panel describes it in the environment.
#[derive(Clone)]
pub struct PanelClient {
    endpoint: String,
    token: String,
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

    async fn send(&self, change: Change) -> Result<(), String> {
        let client = self.clone();
        // ureq is a blocking client; run it off the async runtime.
        tokio::task::spawn_blocking(move || client.send_blocking(change))
            .await
            .map_err(|e| e.to_string())?
    }

    fn send_blocking(&self, change: Change) -> Result<(), String> {
        let agent = ureq::AgentBuilder::new().timeout(REQUEST_LIMIT).build();
        let auth = format!("Bearer {}", self.token);
        let result = match change {
            Change::Unreachable => agent
                .post(&self.endpoint)
                .set("Authorization", &auth)
                .send_json(json!({
                    "key": DISH_KEY,
                    "severity": "warning",
                    "code": DISH_CODE,
                })),
            Change::Reachable => agent
                .delete(&format!("{}/{DISH_KEY}", self.endpoint))
                .set("Authorization", &auth)
                .call(),
        };
        // ureq's own message for a refused request names the URL and status, not the token.
        result.map(drop).map_err(|e| e.to_string())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    Unreachable,
    Reachable,
}

/// Decides when the panel has something to hear.
#[derive(Default)]
struct DishWatch {
    /// What the panel was last told. `None` until the dish answers once, so a
    /// router without a Starlink dish never gets an alert.
    reported: Option<Change>,
    seen: bool,
    failures: u32,
}

impl DishWatch {
    /// Takes one check's result and returns what to tell the panel, if anything.
    /// It keeps returning the change until `sent` confirms it.
    fn check(&mut self, reachable: bool) -> Option<Change> {
        let now = if reachable {
            self.seen = true;
            self.failures = 0;
            Change::Reachable
        } else {
            self.failures = self.failures.saturating_add(1);
            if !self.seen || self.failures < FAILURES_BEFORE_ALERT {
                return None;
            }
            Change::Unreachable
        };
        (self.reported != Some(now)).then_some(now)
    }

    fn sent(&mut self, change: Change) {
        self.reported = Some(change);
    }
}

/// Watch the default dish for as long as the server runs.
pub async fn watch_dish(state: Arc<AppState>, panel: PanelClient) {
    let mut watch = DishWatch::default();
    let mut interval = tokio::time::interval(CHECK_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        let reachable = state.dish.call("", "get_status", None).await.is_ok();
        let Some(change) = watch.check(reachable) else {
            continue;
        };
        match panel.send(change).await {
            Ok(()) => watch.sent(change),
            Err(err) => eprintln!("panel notification failed, will retry: {err}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::{Request, State};
    use axum::Router;
    use http_body_util::BodyExt;
    use std::sync::Mutex;

    /// Feeds results to a watch that always reaches the panel.
    fn changes(watch: &mut DishWatch, results: &[bool]) -> Vec<Option<Change>> {
        results
            .iter()
            .map(|&reachable| {
                let change = watch.check(reachable);
                if let Some(change) = change {
                    watch.sent(change);
                }
                change
            })
            .collect()
    }

    #[test]
    fn stays_silent_without_a_dish() {
        let mut watch = DishWatch::default();
        assert_eq!(changes(&mut watch, &[false; 10]), vec![None; 10]);
    }

    #[test]
    fn alerts_once_after_repeated_failures_and_resolves() {
        let mut watch = DishWatch::default();
        assert_eq!(
            changes(&mut watch, &[true, true, false, false, false, false, true]),
            vec![
                // An alert left open by an earlier run is resolved at the first answer.
                Some(Change::Reachable),
                None,
                None,
                None,
                Some(Change::Unreachable),
                None,
                Some(Change::Reachable),
            ]
        );
    }

    #[test]
    fn a_short_gap_is_not_an_alert() {
        let mut watch = DishWatch::default();
        changes(&mut watch, &[true]);
        assert_eq!(
            changes(&mut watch, &[false, false, true, false, false]),
            vec![None; 5]
        );
    }

    #[test]
    fn retries_until_the_panel_has_it() {
        let mut watch = DishWatch::default();
        changes(&mut watch, &[true, false, false]);
        assert_eq!(watch.check(false), Some(Change::Unreachable));
        assert_eq!(watch.check(false), Some(Change::Unreachable));
        watch.sent(Change::Unreachable);
        assert_eq!(watch.check(false), None);
    }

    #[test]
    fn is_off_without_the_panels_environment() {
        assert!(PanelClient::new("", "token").is_none());
        assert!(PanelClient::new("http://192.168.50.2", " ").is_none());
    }

    type Seen = Arc<Mutex<Vec<(String, String, String, String)>>>;

    #[tokio::test]
    async fn sends_what_the_panel_expects() {
        async fn record(State(seen): State<Seen>, req: Request) {
            let (parts, body) = req.into_parts();
            let auth = parts.headers["authorization"].to_str().unwrap().to_string();
            let body = body.collect().await.unwrap().to_bytes();
            seen.lock().unwrap().push((
                parts.method.to_string(),
                parts.uri.path().to_string(),
                auth,
                String::from_utf8(body.to_vec()).unwrap(),
            ));
        }
        let seen = Seen::default();
        let app = Router::new().fallback(record).with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let panel = PanelClient::new(&url, "secret").unwrap();
        panel.send(Change::Unreachable).await.unwrap();
        panel.send(Change::Reachable).await.unwrap();

        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].0, "POST");
        assert_eq!(seen[0].1, "/api/plugin-api/notifications");
        assert_eq!(seen[0].2, "Bearer secret");
        let body: serde_json::Value = serde_json::from_str(&seen[0].3).unwrap();
        assert_eq!(body["key"], DISH_KEY);
        assert_eq!(body["severity"], "warning");
        assert_eq!(body["code"], DISH_CODE);
        assert_eq!(seen[1].0, "DELETE");
        assert_eq!(
            seen[1].1,
            "/api/plugin-api/notifications/starlink-unreachable"
        );
    }
}
