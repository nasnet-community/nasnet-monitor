//! The stored signal history and the events found in it. One JSON record per
//! line, only appended to between daily clean-ups, to spare the router's flash.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const FILE_NAME: &str = "signal.jsonl";
const DAY: u64 = 86_400;
/// Seconds one stored point covers.
pub const POINT_WIDTH: u64 = 300;
/// Points a response holds at most; longer periods get wider ones.
const MAX_POINTS: u64 = 288;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    GpsLost,
    GpsOff,
    LowSignal,
    UnstableConnection,
    LocationChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

/// Times are Unix seconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub id: u64,
    pub kind: Kind,
    pub severity: Severity,
    pub started_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Point {
    pub t: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sats: Option<f64>,
    /// Percent of the readings with a valid GPS position.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gps: Option<f64>,
    /// Percent of the readings whose signal stood out from the noise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signal: Option<f64>,
    /// Percent of lost pings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loss: Option<f64>,
    pub outages: u32,
    /// An event was open, so this is not what the dish normally looks like.
    pub alert: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Record {
    Point(Point),
    Event(Event),
    Home([f64; 2]),
}

#[derive(Default)]
pub struct Log {
    path: Option<PathBuf>,
    retention: u64,
    cleaned_at: u64,
    points: Vec<Point>,
    events: Vec<Event>,
    home: Option<[f64; 2]>,
}

impl Log {
    /// Reads the log in `dir`. Without a folder it can write to, the log lives
    /// in memory and starts empty after each restart.
    pub fn open(dir: &Path, retention_days: u64) -> Self {
        let path = dir.join(FILE_NAME);
        let mut log = Self {
            retention: retention_days.max(1) * DAY,
            ..Self::default()
        };
        if let Ok(file) = File::open(&path) {
            let lines = BufReader::new(file).split(b'\n').map_while(Result::ok);
            // A line cut short by a power loss is skipped.
            lines
                .filter_map(|line| serde_json::from_slice(&line).ok())
                .for_each(|record| log.apply(record));
        }
        match OpenOptions::new().create(true).append(true).open(&path) {
            Ok(mut file) => {
                // Ends a line that was cut short, so the next record starts its own.
                let _ = file.write_all(b"\n");
                log.path = Some(path);
            }
            Err(err) => eprintln!("signal history is kept in memory only: {err}"),
        }
        log
    }

    pub fn points(&self) -> &[Point] {
        &self.points
    }

    pub fn events(&self) -> &[Event] {
        &self.events
    }

    pub fn home(&self) -> Option<[f64; 2]> {
        self.home
    }

    pub fn add_point(&mut self, point: Point) {
        let now = point.t;
        self.save(Record::Point(point));
        if now >= self.cleaned_at + DAY {
            self.clean(now);
        }
    }

    /// Adds the event, or replaces the one with its id.
    pub fn put_event(&mut self, event: Event) {
        self.save(Record::Event(event));
    }

    pub fn set_home(&mut self, home: [f64; 2]) {
        self.save(Record::Home(home));
    }

    /// The points and events of the last `hours`, newest event first. An open
    /// event is always included.
    pub fn recent(&self, now: u64, hours: u64) -> Recent {
        let period = hours * 3600;
        let since = now.saturating_sub(period);
        let width = period.div_ceil(MAX_POINTS * POINT_WIDTH).max(1) * POINT_WIDTH;
        let points: Vec<_> = self.points.iter().filter(|p| p.t >= since).collect();
        let mut events: Vec<_> = self
            .events
            .iter()
            .filter(|e| e.ended_at.is_none_or(|end| end >= since))
            .cloned()
            .collect();
        events.sort_by_key(|e| std::cmp::Reverse(e.started_at));
        Recent {
            now,
            width,
            points: points
                .chunk_by(|a, b| a.t / width == b.t / width)
                .map(|group| merge(group, width))
                .collect(),
            events,
        }
    }

    fn save(&mut self, record: Record) {
        if let Some(path) = &self.path {
            let line = serde_json::to_string(&record).unwrap_or_default() + "\n";
            let written = OpenOptions::new()
                .append(true)
                .open(path)
                .and_then(|mut file| file.write_all(line.as_bytes()));
            if let Err(err) = written {
                eprintln!("could not store the signal history: {err}");
            }
        }
        self.apply(record);
    }

    fn apply(&mut self, record: Record) {
        match record {
            Record::Point(point) => self.points.push(point),
            Record::Event(event) => match self.events.iter_mut().find(|e| e.id == event.id) {
                Some(known) => *known = event,
                None => self.events.push(event),
            },
            Record::Home(home) => self.home = Some(home),
        }
    }

    /// Forgets what is older than the retention and rewrites the file.
    fn clean(&mut self, now: u64) {
        self.cleaned_at = now;
        let since = now.saturating_sub(self.retention);
        self.points.retain(|p| p.t >= since);
        self.events
            .retain(|e| e.ended_at.is_none_or(|end| end >= since));
        if let Some(path) = &self.path {
            if let Err(err) = self.rewrite(path) {
                eprintln!("could not clean up the signal history: {err}");
            }
        }
    }

    fn rewrite(&self, path: &Path) -> std::io::Result<()> {
        let draft = path.with_extension("tmp");
        let mut file = BufWriter::new(File::create(&draft)?);
        let records = (self.home.iter().map(|h| Record::Home(*h)))
            .chain(self.events.iter().cloned().map(Record::Event))
            .chain(self.points.iter().cloned().map(Record::Point));
        for record in records {
            serde_json::to_writer(&mut file, &record)?;
            file.write_all(b"\n")?;
        }
        file.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        fs::rename(draft, path)
    }
}

#[derive(Debug, Serialize)]
pub struct Recent {
    pub now: u64,
    /// Seconds one point covers.
    pub width: u64,
    pub points: Vec<Point>,
    pub events: Vec<Event>,
}

fn merge(group: &[&Point], width: u64) -> Point {
    let mean = |field: fn(&Point) -> Option<f64>| {
        let values: Vec<f64> = group.iter().filter_map(|p| field(p)).collect();
        (!values.is_empty()).then(|| tenth(values.iter().sum::<f64>() / values.len() as f64))
    };
    Point {
        t: group[0].t / width * width,
        sats: mean(|p| p.sats),
        gps: mean(|p| p.gps),
        signal: mean(|p| p.signal),
        loss: mean(|p| p.loss),
        outages: group.iter().map(|p| p.outages).sum(),
        alert: group.iter().any(|p| p.alert),
    }
}

/// Rounds to one decimal, which is all the chart shows.
pub fn tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own for one test, removed when it ends.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let name = format!("nasnet-monitor-{name}-{}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn point(t: u64, sats: f64) -> Point {
        Point {
            t,
            sats: Some(sats),
            ..Point::default()
        }
    }

    fn event(id: u64, started_at: u64, ended_at: Option<u64>) -> Event {
        Event {
            id,
            kind: Kind::GpsLost,
            severity: Severity::Info,
            started_at,
            ended_at,
        }
    }

    #[test]
    fn survives_a_restart_and_a_cut_line() {
        let dir = TempDir::new("restart");
        let mut log = Log::open(&dir.0, 7);
        log.add_point(point(DAY, 12.0));
        log.put_event(event(1, DAY, None));
        log.put_event(event(1, DAY, Some(DAY + 60)));
        log.set_home([1.0, 2.0]);
        let mut file = OpenOptions::new()
            .append(true)
            .open(dir.0.join(FILE_NAME))
            .unwrap();
        file.write_all(b"{\"point\":{\"t\":8").unwrap();

        let mut log = Log::open(&dir.0, 7);
        log.add_point(point(DAY + 300, 13.0));

        let log = Log::open(&dir.0, 7);
        assert_eq!(log.points(), [point(DAY, 12.0), point(DAY + 300, 13.0)]);
        assert_eq!(log.events(), [event(1, DAY, Some(DAY + 60))]);
        assert_eq!(log.home(), Some([1.0, 2.0]));
    }

    #[test]
    fn forgets_what_is_older_than_the_retention() {
        let dir = TempDir::new("retention");
        let mut log = Log::open(&dir.0, 1);
        log.put_event(event(1, DAY, Some(DAY + 60)));
        log.put_event(event(2, DAY, None));
        log.add_point(point(DAY, 12.0));
        log.add_point(point(3 * DAY, 13.0));

        let log = Log::open(&dir.0, 1);
        assert_eq!(log.points(), [point(3 * DAY, 13.0)]);
        assert_eq!(log.events(), [event(2, DAY, None)]);
    }

    #[test]
    fn works_without_a_folder() {
        let mut log = Log::open(Path::new("/nonexistent"), 7);
        log.add_point(point(DAY, 12.0));
        assert_eq!(log.points().len(), 1);
    }

    #[test]
    fn long_periods_get_wider_points() {
        let mut log = Log::default();
        let now = 100 * DAY;
        for i in 0..7 * 288 {
            log.points
                .push(point(now - 7 * DAY + i * 300, (i % 2) as f64));
        }
        let day = log.recent(now, 24);
        assert_eq!((day.width, day.points.len()), (300, 288));
        let week = log.recent(now, 7 * 24);
        assert_eq!(week.width, 2100);
        // The period may start and end inside a point.
        assert!((288..=289).contains(&week.points.len()));
        assert!((0.4..=0.6).contains(&week.points[1].sats.unwrap()));
    }

    #[test]
    fn recent_events_include_open_ones() {
        let mut log = Log::default();
        log.put_event(event(1, DAY, None));
        log.put_event(event(2, 2 * DAY, Some(2 * DAY + 60)));
        log.put_event(event(3, 9 * DAY, Some(9 * DAY + 60)));
        let ids: Vec<_> = log
            .recent(10 * DAY, 48)
            .events
            .iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, [3, 1]);
    }
}
