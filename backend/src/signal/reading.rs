//! What one look at the dish says about its signal.

use serde_json::Value;

/// The dish settles during its first minutes, when nothing it reports is unusual.
const SETTLING_S: f64 = 900.0;
/// Seconds of the dish's per-second history that make up one reading.
const LOSS_WINDOW: usize = 30;
/// Outages the dish or its owner causes, or that a blocked sky explains.
const ORDINARY_CAUSES: [&str; 11] = [
    "UNKNOWN",
    "BOOTING",
    "STOWED",
    "THERMAL_SHUTDOWN",
    "NO_SCHEDULE",
    "OBSTRUCTED",
    "ACTUATOR_ACTIVITY",
    "CABLE_TEST",
    "SLEEPING",
    "MOVING_WHILE_NOT_ALLOWED",
    "INHIBIT_RF",
];
/// Of those, the ones during which the dish does not listen to the sky.
const IDLE_CAUSES: [&str; 6] = [
    "BOOTING",
    "STOWED",
    "THERMAL_SHUTDOWN",
    "CABLE_TEST",
    "SLEEPING",
    "INHIBIT_RF",
];

/// A field the dish's firmware does not report is `None`.
#[derive(Clone, Debug, Default)]
pub struct Reading {
    /// Starting, stowed, asleep or switched off: its signal says nothing.
    pub idle: bool,
    pub obstructed: bool,
    pub gps_off: bool,
    pub gps_valid: Option<bool>,
    pub gps_sats: Option<f64>,
    /// Whether the signal stands out from the noise.
    pub signal_ok: Option<bool>,
    /// Share of lost pings, 0 to 1.
    pub loss: Option<f64>,
    /// The dish is in an outage that has no ordinary cause.
    pub in_outage: bool,
    /// Start of each recorded outage without an ordinary cause, on the dish's
    /// own clock. `None` when the dish did not hand out its history.
    pub outages: Option<Vec<i64>>,
    /// Latitude and longitude, when the owner lets the dish share them.
    pub location: Option<[f64; 2]>,
}

impl Reading {
    pub fn parse(status: &Value, history: Option<&Value>, location: Option<&Value>) -> Self {
        let status = &status["dishGetStatus"];
        let gps = &status["gpsStats"];
        let cause = status["outage"]["cause"].as_str();
        let uptime = number(&status["deviceState"]["uptimeS"]);
        let idle = status["stowRequested"] == true
            || status["alerts"]["isPowerSaveIdle"] == true
            || uptime.is_some_and(|s| s < SETTLING_S)
            || cause.is_some_and(|c| IDLE_CAUSES.contains(&c));
        let history = history.map(|h| &h["dishGetHistory"]);
        Self {
            idle,
            obstructed: status["obstructionStats"]["currentlyObstructed"] == true,
            gps_off: gps["inhibitGps"] == true,
            gps_valid: gps["gpsValid"].as_bool(),
            gps_sats: number(&gps["gpsSats"]),
            signal_ok: status["isSnrAboveNoiseFloor"]
                .as_bool()
                .map(|above| above && status["isSnrPersistentlyLow"] != true),
            loss: history
                .and_then(recent_loss)
                .or_else(|| number(&status["popPingDropRate"])),
            in_outage: cause.is_some_and(unexplained),
            outages: history.map(outage_starts),
            location: location.and_then(coordinates),
        }
    }
}

fn unexplained(cause: &str) -> bool {
    !ORDINARY_CAUSES.contains(&cause)
}

/// Protobuf's JSON writes 64-bit integers as strings.
fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|n| n.is_finite())
}

/// Mean ping loss over the newest samples of the dish's ring buffer.
fn recent_loss(history: &Value) -> Option<f64> {
    let samples = history["popPingDropRate"].as_array()?;
    let written = number(&history["current"])? as usize;
    let count = samples.len().min(written).min(LOSS_WINDOW);
    let sum: f64 = (1..=count)
        .filter_map(|back| number(&samples[(written - back) % samples.len()]))
        .sum();
    (count > 0).then(|| (sum / count as f64).clamp(0.0, 1.0))
}

fn outage_starts(history: &Value) -> Vec<i64> {
    let outages = history["outages"].as_array();
    outages
        .into_iter()
        .flatten()
        .filter(|o| o["cause"].as_str().is_some_and(unexplained))
        .filter_map(|o| {
            let start = &o["startTimestampNs"];
            start.as_i64().or_else(|| start.as_str()?.parse().ok())
        })
        .collect()
}

fn coordinates(location: &Value) -> Option<[f64; 2]> {
    let lla = &location["getLocation"]["lla"];
    let at = [number(&lla["lat"])?, number(&lla["lon"])?];
    (at != [0.0, 0.0]).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn status(extra: Value) -> Value {
        let mut status = json!({ "deviceState": { "uptimeS": "86400" } });
        for (key, value) in extra.as_object().unwrap() {
            status[key] = value.clone();
        }
        json!({ "dishGetStatus": status })
    }

    #[test]
    fn reads_the_signal() {
        let reading = Reading::parse(
            &status(json!({
                "gpsStats": { "gpsValid": true, "gpsSats": 14, "inhibitGps": false },
                "isSnrAboveNoiseFloor": true,
                "isSnrPersistentlyLow": false,
                "popPingDropRate": 0.25,
            })),
            None,
            Some(&json!({ "getLocation": { "lla": { "lat": 10.5, "lon": 20.5 } } })),
        );
        assert!(!reading.idle);
        assert_eq!(reading.gps_valid, Some(true));
        assert_eq!(reading.gps_sats, Some(14.0));
        assert_eq!(reading.signal_ok, Some(true));
        assert_eq!(reading.loss, Some(0.25));
        assert_eq!(reading.location, Some([10.5, 20.5]));
    }

    #[test]
    fn a_persistently_low_signal_is_not_ok() {
        let low = json!({ "isSnrAboveNoiseFloor": true, "isSnrPersistentlyLow": true });
        let reading = Reading::parse(&status(low), None, None);
        assert_eq!(reading.signal_ok, Some(false));
    }

    #[test]
    fn missing_fields_are_unknown() {
        let reading = Reading::parse(&status(json!({})), None, None);
        assert_eq!(reading.gps_valid, None);
        assert_eq!(reading.signal_ok, None);
        assert_eq!(reading.loss, None);
        assert_eq!(reading.location, None);
    }

    #[test]
    fn a_starting_stowed_or_sleeping_dish_is_idle() {
        for extra in [
            json!({ "deviceState": { "uptimeS": "60" } }),
            json!({ "stowRequested": true }),
            json!({ "alerts": { "isPowerSaveIdle": true } }),
            json!({ "outage": { "cause": "BOOTING" } }),
        ] {
            assert!(Reading::parse(&status(extra), None, None).idle);
        }
    }

    #[test]
    fn leaves_out_outages_with_an_ordinary_cause() {
        let history = json!({ "dishGetHistory": { "outages": [
            { "cause": "OBSTRUCTED", "startTimestampNs": "1" },
            { "cause": "NO_DOWNLINK", "startTimestampNs": "2" },
            { "cause": "NO_SCHEDULE", "startTimestampNs": "3" },
            { "cause": "NO_PINGS", "startTimestampNs": "4" },
        ] } });
        let now = status(json!({ "outage": { "cause": "NO_DOWNLINK" } }));
        let reading = Reading::parse(&now, Some(&history), None);
        assert_eq!(reading.outages, Some(vec![2, 4]));
        assert!(reading.in_outage);
    }

    #[test]
    fn loss_comes_from_the_newest_samples() {
        let mut samples = vec![0.0; 900];
        // 910 samples written: the newest ten wrapped around to the start.
        samples[..10].fill(1.0);
        samples[880..].fill(0.5);
        let history = json!({ "dishGetHistory": { "current": "910", "popPingDropRate": samples } });
        let reading = Reading::parse(&status(json!({})), Some(&history), None);
        assert!((reading.loss.unwrap() - 20.0 / 30.0).abs() < 1e-9);
    }
}
