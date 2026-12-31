//! Finds signs of jamming or interference in the readings, by comparing them
//! with what the dish normally reports.

use std::collections::VecDeque;

use super::log::{tenth, Event, Kind, Log, Point, Severity, POINT_WIDTH};
use super::reading::Reading;

/// Bad readings in a row, 30 seconds apart, before an event opens.
const OPEN_AFTER: u32 = 4;
/// Readings in a row without the sign before its event ends.
const END_AFTER: u32 = 10;
/// Seconds after which an event is no longer a short dip.
const LONG: u64 = 600;
/// An event is repeated when it is at least the third of its kind in an hour.
const REPEATS: usize = 3;
const REPEAT_WINDOW: u64 = 3600;

/// Outages in this many seconds that count as repeated.
const OUTAGE_WINDOW: u64 = 900;
const MIN_OUTAGES: f64 = 3.0;
/// Average ping loss that disturbs every connection.
const MIN_LOSS_PCT: f64 = 20.0;
/// How far above its usual value the dish's outages or loss must be.
const TIMES_USUAL: f64 = 3.0;
/// Fewer satellites than this are too few to see a sudden drop in.
const MIN_USUAL_SATS: f64 = 6.0;
/// Stored points, an hour of them, needed to know what is usual.
const MIN_POINTS: usize = 12;

const FAR_KM: f64 = 10.0;
/// Seconds at a new place after which the dish has moved there.
const MOVED_AFTER: u64 = 86_400;

const KINDS: [Kind; 5] = [
    Kind::GpsLost,
    Kind::GpsOff,
    Kind::LowSignal,
    Kind::UnstableConnection,
    Kind::LocationChanged,
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Check {
    Bad(Severity),
    Good,
    /// The dish cannot tell, or has a reason that is not interference.
    Unknown,
}

#[derive(Default)]
struct Track {
    /// Times of the first bad reading in a row, and of the first other one after it.
    bad_since: u64,
    calm_since: u64,
    bad: u32,
    calm: u32,
}

#[derive(Default)]
pub struct Detector {
    tracks: [Track; KINDS.len()],
    bucket: Bucket,
    usual: Usual,
    signal_seen: bool,
    /// The outages of the last look, and when the recent ones were noticed. The
    /// dish keeps its own clock, so the two are never compared.
    known_outages: Option<Vec<i64>>,
    recent_outages: VecDeque<u64>,
    /// Where the dish is while away from home, and since when.
    away: Option<([f64; 2], u64)>,
}

impl Detector {
    pub fn new(log: &Log) -> Self {
        Self {
            usual: Usual::of(log.points()),
            signal_seen: log.points().iter().any(|p| p.signal > Some(0.0)),
            ..Self::default()
        }
    }

    /// Takes one look at the dish, or `None` when it did not answer.
    pub fn check(&mut self, now: u64, reading: Option<&Reading>, log: &mut Log) {
        let outages = reading.map_or(0, |r| self.count_new_outages(now, r));
        let checks = match reading {
            Some(reading) => self.judge(now, reading, log),
            None => [Check::Unknown; KINDS.len()],
        };
        for (i, kind) in KINDS.into_iter().enumerate() {
            self.follow(i, kind, checks[i], now, log);
        }
        raise_combined(log);

        if let Some(point) = self.bucket.start(now) {
            log.add_point(point);
            self.usual = Usual::of(log.points());
        }
        if let Some(reading) = reading.filter(|r| !r.idle) {
            self.bucket.add(reading, outages, log.is_alerting());
        }
    }

    /// Checks in the order of `KINDS`.
    fn judge(&mut self, now: u64, r: &Reading, log: &mut Log) -> [Check; KINDS.len()] {
        let gps_off = bad_if(r.gps_off, Severity::Info);
        if r.idle {
            let unknown = Check::Unknown;
            return [unknown, gps_off, unknown, unknown, unknown];
        }
        let clear_sky = !r.obstructed;
        self.signal_seen |= r.signal_ok == Some(true);
        [
            self.gps(r),
            gps_off,
            match r.signal_ok {
                // Firmware that never reports a good signal does not report it at all.
                Some(ok) if clear_sky && self.signal_seen => bad_if(!ok, Severity::Info),
                _ => Check::Unknown,
            },
            if clear_sky {
                self.connection(r)
            } else {
                Check::Unknown
            },
            r.location
                .map_or(Check::Unknown, |at| self.location(now, at, log)),
        ]
    }

    fn gps(&self, r: &Reading) -> Check {
        if r.gps_off {
            return Check::Unknown;
        }
        let dropped = match (r.gps_sats, self.usual.sats) {
            (Some(sats), Some(usual)) => usual >= MIN_USUAL_SATS && sats < usual / 2.0,
            _ => false,
        };
        match r.gps_valid {
            Some(valid) => bad_if(!valid || dropped, Severity::Info),
            None => Check::Unknown,
        }
    }

    fn connection(&self, r: &Reading) -> Check {
        let usual = self.usual.outages.unwrap_or_default();
        if self.recent_outages.len() as f64 >= MIN_OUTAGES.max(usual * TIMES_USUAL) {
            return Check::Bad(Severity::Warning);
        }
        let usual = self.usual.loss.unwrap_or_default();
        let lossy = r
            .loss
            .is_some_and(|loss| loss * 100.0 >= MIN_LOSS_PCT.max(usual * TIMES_USUAL));
        bad_if(r.in_outage || lossy, Severity::Info)
    }

    fn location(&mut self, now: u64, at: [f64; 2], log: &mut Log) -> Check {
        let Some(home) = log.home() else {
            log.set_home(rounded(at));
            return Check::Good;
        };
        if distance_km(home, at) <= FAR_KM {
            self.away = None;
            return Check::Good;
        }
        let (place, since) = match self.away {
            Some((place, since)) if distance_km(place, at) <= FAR_KM => (place, since),
            _ => (at, now),
        };
        if now >= since + MOVED_AFTER {
            self.away = None;
            log.set_home(rounded(at));
            return Check::Good;
        }
        self.away = Some((place, since));
        Check::Bad(Severity::Warning)
    }

    fn count_new_outages(&mut self, now: u64, r: &Reading) -> u32 {
        while (self.recent_outages.front()).is_some_and(|t| t + OUTAGE_WINDOW <= now) {
            self.recent_outages.pop_front();
        }
        let Some(outages) = &r.outages else {
            return 0;
        };
        // Those from before the first look are old news.
        let known = self.known_outages.replace(outages.clone());
        if r.idle || r.obstructed {
            return 0;
        }
        let new = known.map_or(0, |known| {
            outages
                .iter()
                .filter(|start| !known.contains(start))
                .count()
        });
        self.recent_outages.extend(std::iter::repeat_n(now, new));
        new as u32
    }

    /// Opens, raises and ends the event of one kind.
    fn follow(&mut self, i: usize, kind: Kind, check: Check, now: u64, log: &mut Log) {
        let track = &mut self.tracks[i];
        if let Check::Bad(_) = check {
            if track.bad == 0 {
                track.bad_since = now;
            }
            track.bad += 1;
            track.calm = 0;
        } else {
            if track.calm == 0 {
                track.calm_since = now;
            }
            track.calm += 1;
            track.bad = 0;
        }

        let open = log.open_event(kind).cloned();
        match (check, open) {
            (Check::Bad(least), Some(event)) => {
                let long = now >= event.started_at + LONG;
                let severity = if long && kind != Kind::GpsOff {
                    least.max(Severity::Warning)
                } else {
                    least
                };
                if severity > event.severity {
                    log.put_event(Event { severity, ..event });
                }
            }
            (Check::Bad(least), None) if track.bad >= OPEN_AFTER => {
                let started_at = track.bad_since;
                let earlier = log
                    .events()
                    .iter()
                    .filter(|e| e.kind == kind && e.started_at + REPEAT_WINDOW > started_at);
                let repeated = earlier.count() + 1 >= REPEATS && kind != Kind::GpsOff;
                log.put_event(Event {
                    id: log.events().iter().map(|e| e.id).max().unwrap_or(0) + 1,
                    kind,
                    severity: if repeated {
                        least.max(Severity::Warning)
                    } else {
                        least
                    },
                    started_at,
                    ended_at: None,
                });
            }
            (Check::Good | Check::Unknown, Some(event)) if track.calm >= END_AFTER => {
                log.put_event(Event {
                    ended_at: Some(track.calm_since),
                    ..event
                });
            }
            _ => {}
        }
    }
}

/// Several signs at once hardly have another cause than jamming.
fn raise_combined(log: &mut Log) {
    let open: Vec<_> = log.alerts().cloned().collect();
    if open.len() > 1 {
        for event in open {
            if event.severity < Severity::Critical {
                log.put_event(Event {
                    severity: Severity::Critical,
                    ..event
                });
            }
        }
    }
}

impl Log {
    fn open_event(&self, kind: Kind) -> Option<&Event> {
        self.events()
            .iter()
            .find(|e| e.kind == kind && e.ended_at.is_none())
    }

    /// Open events that point to interference. GPS that is switched off does not.
    pub fn alerts(&self) -> impl Iterator<Item = &Event> {
        self.events()
            .iter()
            .filter(|e| e.ended_at.is_none() && e.kind != Kind::GpsOff)
    }

    fn is_alerting(&self) -> bool {
        self.alerts().next().is_some()
    }
}

fn bad_if(bad: bool, severity: Severity) -> Check {
    if bad {
        Check::Bad(severity)
    } else {
        Check::Good
    }
}

/// What the dish reports while nothing is wrong.
#[derive(Default)]
struct Usual {
    sats: Option<f64>,
    /// Percent of lost pings.
    loss: Option<f64>,
    /// Outages per `OUTAGE_WINDOW`.
    outages: Option<f64>,
}

impl Usual {
    fn of(points: &[Point]) -> Self {
        let calm: Vec<_> = points.iter().filter(|p| !p.alert).collect();
        let median = |field: fn(&Point) -> Option<f64>| {
            let mut values: Vec<_> = calm.iter().filter_map(|p| field(p)).collect();
            values.sort_by(f64::total_cmp);
            (values.len() >= MIN_POINTS).then(|| values[values.len() / 2])
        };
        let outages: u32 = calm.iter().map(|p| p.outages).sum();
        let windows = calm.len() as f64 * POINT_WIDTH as f64 / OUTAGE_WINDOW as f64;
        Self {
            sats: median(|p| p.sats),
            loss: median(|p| p.loss),
            outages: (calm.len() >= MIN_POINTS).then(|| f64::from(outages) / windows),
        }
    }
}

/// Gathers readings into one stored point.
#[derive(Default)]
struct Bucket {
    t: u64,
    readings: u32,
    sats: Mean,
    gps: Mean,
    signal: Mean,
    loss: Mean,
    outages: u32,
    alert: bool,
}

#[derive(Default)]
struct Mean {
    sum: f64,
    count: u32,
}

impl Mean {
    fn add(&mut self, value: Option<f64>) {
        if let Some(value) = value {
            self.sum += value;
            self.count += 1;
        }
    }

    fn get(&self) -> Option<f64> {
        (self.count > 0).then(|| tenth(self.sum / f64::from(self.count)))
    }
}

impl Bucket {
    /// Moves on to the period of `now`, returning the point of the previous one.
    fn start(&mut self, now: u64) -> Option<Point> {
        let t = now / POINT_WIDTH * POINT_WIDTH;
        if t == self.t {
            return None;
        }
        let done = std::mem::replace(
            self,
            Self {
                t,
                ..Self::default()
            },
        );
        (done.readings > 0).then(|| Point {
            t: done.t,
            sats: done.sats.get(),
            gps: done.gps.get(),
            signal: done.signal.get(),
            loss: done.loss.get(),
            outages: done.outages,
            alert: done.alert,
        })
    }

    fn add(&mut self, r: &Reading, outages: u32, alert: bool) {
        let percent = |ok: bool| if ok { 100.0 } else { 0.0 };
        self.readings += 1;
        self.sats.add(r.gps_sats);
        self.gps.add(r.gps_valid.map(percent));
        self.signal.add(r.signal_ok.map(percent));
        self.loss.add(r.loss.map(|loss| loss * 100.0));
        self.outages += outages;
        self.alert |= alert;
    }
}

/// About a kilometre: enough to notice a move without storing the address.
fn rounded(at: [f64; 2]) -> [f64; 2] {
    at.map(|degrees| (degrees * 100.0).round() / 100.0)
}

fn distance_km([lat1, lon1]: [f64; 2], [lat2, lon2]: [f64; 2]) -> f64 {
    let (a, b) = (lat1.to_radians(), lat2.to_radians());
    let half_lat = ((b - a) / 2.0).sin();
    let half_lon = ((lon2 - lon1).to_radians() / 2.0).sin();
    let h = half_lat.powi(2) + a.cos() * b.cos() * half_lon.powi(2);
    2.0 * 6371.0 * h.sqrt().min(1.0).asin()
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: u64 = 1_800_000_000;

    /// A dish that is checked every 30 seconds.
    struct Dish {
        detector: Detector,
        log: Log,
        now: u64,
    }

    impl Dish {
        fn new() -> Self {
            Self {
                detector: Detector::default(),
                log: Log::default(),
                now: START,
            }
        }

        /// A dish with two hours of normal history.
        fn settled() -> Self {
            let mut dish = Self::new();
            dish.see(240, &healthy());
            assert!(dish.log.events().is_empty());
            dish
        }

        fn see(&mut self, times: u32, reading: &Reading) {
            for _ in 0..times {
                self.detector.check(self.now, Some(reading), &mut self.log);
                self.now += 30;
            }
        }

        fn events(&self) -> Vec<(Kind, Severity, bool)> {
            let event = |e: &Event| (e.kind, e.severity, e.ended_at.is_none());
            self.log.events().iter().map(event).collect()
        }
    }

    fn healthy() -> Reading {
        Reading {
            gps_valid: Some(true),
            gps_sats: Some(14.0),
            signal_ok: Some(true),
            loss: Some(0.0),
            location: Some([10.0, 20.0]),
            ..Reading::default()
        }
    }

    fn no_gps() -> Reading {
        Reading {
            gps_valid: Some(false),
            gps_sats: Some(0.0),
            ..healthy()
        }
    }

    #[test]
    fn a_short_gap_is_no_event() {
        let mut dish = Dish::settled();
        dish.see(OPEN_AFTER - 1, &no_gps());
        dish.see(1, &healthy());
        dish.see(OPEN_AFTER - 1, &no_gps());
        assert!(dish.events().is_empty());
    }

    #[test]
    fn a_dip_is_info_and_a_long_loss_a_warning() {
        let mut dish = Dish::settled();
        let start = dish.now;
        dish.see(OPEN_AFTER, &no_gps());
        assert_eq!(dish.events(), [(Kind::GpsLost, Severity::Info, true)]);
        dish.see(20, &no_gps());
        assert_eq!(dish.events(), [(Kind::GpsLost, Severity::Warning, true)]);

        let end = dish.now;
        dish.see(END_AFTER - 1, &healthy());
        assert_eq!(dish.log.events()[0].ended_at, None);
        dish.see(1, &healthy());
        assert_eq!(dish.log.events()[0].started_at, start);
        assert_eq!(dish.log.events()[0].ended_at, Some(end));
    }

    #[test]
    fn the_third_dip_in_an_hour_is_a_warning() {
        let mut dish = Dish::settled();
        for _ in 0..3 {
            dish.see(OPEN_AFTER, &no_gps());
            dish.see(END_AFTER, &healthy());
        }
        let severities: Vec<_> = dish.events().iter().map(|e| e.1).collect();
        assert_eq!(
            severities,
            [Severity::Info, Severity::Info, Severity::Warning]
        );
    }

    #[test]
    fn several_signs_at_once_are_critical() {
        let mut dish = Dish::settled();
        let jammed = Reading {
            signal_ok: Some(false),
            loss: Some(0.6),
            ..no_gps()
        };
        dish.see(OPEN_AFTER, &jammed);
        assert_eq!(
            dish.events(),
            [
                (Kind::GpsLost, Severity::Critical, true),
                (Kind::LowSignal, Severity::Critical, true),
                (Kind::UnstableConnection, Severity::Critical, true),
            ]
        );
    }

    #[test]
    fn fewer_satellites_than_usual_are_a_gps_event() {
        let few = Reading {
            gps_sats: Some(5.0),
            ..healthy()
        };
        let mut dish = Dish::settled();
        dish.see(OPEN_AFTER, &few);
        assert_eq!(dish.events(), [(Kind::GpsLost, Severity::Info, true)]);

        // A dish that has always seen this few is fine.
        let mut dish = Dish::new();
        dish.see(300, &few);
        assert!(dish.events().is_empty());
    }

    #[test]
    fn switched_off_gps_is_noted_but_no_alert() {
        let mut dish = Dish::settled();
        let off = Reading {
            gps_off: true,
            ..no_gps()
        };
        dish.see(60, &off);
        assert_eq!(dish.events(), [(Kind::GpsOff, Severity::Info, true)]);
        assert!(!dish.log.is_alerting());
    }

    #[test]
    fn an_idle_dish_raises_nothing() {
        let mut dish = Dish::settled();
        let idle = Reading {
            idle: true,
            signal_ok: Some(false),
            loss: Some(1.0),
            ..no_gps()
        };
        dish.see(60, &idle);
        assert!(dish.events().is_empty());
    }

    #[test]
    fn a_blocked_sky_explains_a_bad_signal() {
        let mut dish = Dish::settled();
        let blocked = Reading {
            obstructed: true,
            signal_ok: Some(false),
            loss: Some(1.0),
            ..healthy()
        };
        dish.see(60, &blocked);
        assert!(dish.events().is_empty());
    }

    #[test]
    fn firmware_without_the_signal_field_raises_nothing() {
        let mut dish = Dish::new();
        let silent = Reading {
            signal_ok: Some(false),
            ..healthy()
        };
        dish.see(60, &silent);
        assert!(dish.events().is_empty());
    }

    #[test]
    fn repeated_outages_are_a_warning() {
        let mut dish = Dish::settled();
        let with = |outages: &[i64]| Reading {
            outages: Some(outages.to_vec()),
            ..healthy()
        };
        // Four from before the first look at the list, and a new one: not enough.
        dish.see(1, &with(&[1, 2, 3, 4]));
        dish.see(10, &with(&[1, 2, 3, 4, 5]));
        assert!(dish.events().is_empty());
        dish.see(OPEN_AFTER, &with(&[1, 2, 3, 4, 5, 6, 7]));
        assert_eq!(
            dish.events(),
            [(Kind::UnstableConnection, Severity::Warning, true)]
        );
        dish.see(40, &with(&[7]));
        assert!(!dish.log.is_alerting());
    }

    #[test]
    fn an_unexpected_location_is_a_warning_until_the_dish_has_moved() {
        let mut dish = Dish::settled();
        let elsewhere = Reading {
            location: Some([12.0, 20.0]),
            ..healthy()
        };
        dish.see(OPEN_AFTER, &elsewhere);
        assert_eq!(
            dish.events(),
            [(Kind::LocationChanged, Severity::Warning, true)]
        );
        dish.see(24 * 120, &elsewhere);
        dish.see(END_AFTER, &elsewhere);
        assert!(!dish.log.is_alerting());
        assert_eq!(dish.log.home(), Some([12.0, 20.0]));
    }

    #[test]
    fn a_dish_that_stops_answering_ends_its_events() {
        let mut dish = Dish::settled();
        dish.see(OPEN_AFTER, &no_gps());
        for _ in 0..END_AFTER {
            dish.detector.check(dish.now, None, &mut dish.log);
            dish.now += 30;
        }
        assert!(!dish.log.is_alerting());
    }

    #[test]
    fn stores_a_point_every_five_minutes() {
        let mut dish = Dish::new();
        dish.see(21, &healthy());
        let points = dish.log.points();
        assert_eq!(points.len(), 2);
        assert_eq!(points[1].t, START + 300);
        assert_eq!(points[1].sats, Some(14.0));
        assert_eq!(points[1].signal, Some(100.0));
    }

    #[test]
    fn measures_distances() {
        let km = distance_km([0.0, 0.0], [1.0, 0.0]);
        assert!((km - 111.2).abs() < 0.1, "{km}");
    }
}
