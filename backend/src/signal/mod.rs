//! Watches the default dish: keeps a history of its signal, looks for signs of
//! jamming in it, and tells NASNET Panel about them and about a dish that
//! stopped answering.

mod detect;
pub mod log;
mod reading;

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::notify::{Alert, DishWatch, Notice, PanelClient};
use crate::AppState;
use detect::Detector;
use log::{Kind, Log, Severity};
use reading::Reading;

const CHECK_INTERVAL: Duration = Duration::from_secs(30);
/// Checks between two tries when the dish does not share its location.
const LOCATION_RETRY: u32 = 20;
const INTERFERENCE_KEY: &str = "starlink-interference";
/// Before this the clock is not set yet: routers start without one.
const CLOCK_IS_SET: u64 = 1_700_000_000;

/// Watch the default dish for as long as the server runs.
pub async fn watch(state: Arc<AppState>, panel: Option<PanelClient>) {
    let mut detector = Detector::new(&state.signal());
    let mut dish = DishWatch::default();
    let mut unreachable = Notice::new(DishWatch::KEY);
    let mut interference = Notice::new(INTERFERENCE_KEY);
    let mut location_wait: u32 = 0;
    let mut interval = tokio::time::interval(CHECK_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        let status = ask(&state, "get_status").await;
        let reading = match &status {
            Some(status) => {
                let history = ask(&state, "get_history").await;
                let location = if location_wait == 0 {
                    ask(&state, "get_location").await
                } else {
                    None
                };
                location_wait = match location {
                    Some(_) => 0,
                    None => location_wait.checked_sub(1).unwrap_or(LOCATION_RETRY),
                };
                Some(Reading::parse(status, history.as_ref(), location.as_ref()))
            }
            None => None,
        };

        let now = unix_now();
        let alert = {
            let mut log = state.signal();
            if now >= CLOCK_IS_SET {
                detector.check(now, reading.as_ref(), &mut log);
            }
            interference_alert(&log)
        };

        let answers = dish.check(status.is_some());
        if let Some(panel) = &panel {
            if let Some(alert) = answers {
                unreachable.tell(panel, alert).await;
            }
            interference.tell(panel, alert).await;
        }
    }
}

pub fn unix_now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs())
}

async fn ask(state: &AppState, request: &str) -> Option<Value> {
    let answer = state.dish.call("", request, None).await.ok()?;
    serde_json::from_str(&answer).ok()
}

/// The one notification for all open events: the sign itself while there is
/// one, or jamming when several came together.
fn interference_alert(log: &Log) -> Option<Alert> {
    let worst = log.alerts().max_by_key(|event| event.severity)?;
    let code = match (worst.severity, worst.kind) {
        (Severity::Critical, _) => "possible-jamming",
        (_, Kind::GpsLost | Kind::GpsOff) => "gps-lost",
        (_, Kind::LowSignal) => "low-signal",
        (_, Kind::UnstableConnection) => "unstable-connection",
        (_, Kind::LocationChanged) => "location-changed",
    };
    Some(Alert {
        code,
        severity: match worst.severity {
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Critical => "critical",
        },
    })
}

#[cfg(test)]
mod tests {
    use super::log::Event;
    use super::*;

    fn log_with(events: &[(Kind, Severity, Option<u64>)]) -> Log {
        let mut log = Log::default();
        for (id, &(kind, severity, ended_at)) in events.iter().enumerate() {
            log.put_event(Event {
                id: id as u64,
                kind,
                severity,
                started_at: 1,
                ended_at,
            });
        }
        log
    }

    #[test]
    fn names_the_only_sign() {
        let log = log_with(&[
            (Kind::LowSignal, Severity::Critical, Some(2)),
            (Kind::GpsLost, Severity::Warning, None),
            (Kind::GpsOff, Severity::Info, None),
        ]);
        let alert = interference_alert(&log).unwrap();
        assert_eq!((alert.code, alert.severity), ("gps-lost", "warning"));
    }

    #[test]
    fn several_signs_are_possible_jamming() {
        let log = log_with(&[
            (Kind::GpsLost, Severity::Critical, None),
            (Kind::LowSignal, Severity::Critical, None),
        ]);
        let alert = interference_alert(&log).unwrap();
        assert_eq!(
            (alert.code, alert.severity),
            ("possible-jamming", "critical")
        );
    }

    #[test]
    fn ended_events_raise_nothing() {
        let log = log_with(&[(Kind::GpsLost, Severity::Warning, Some(2))]);
        assert!(interference_alert(&log).is_none());
    }
}
