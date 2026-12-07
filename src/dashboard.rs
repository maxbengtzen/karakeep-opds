//! GET /api/dashboard returns a small card for a homepage dashboard: a few aggregates as JSON.
//! The counters live in memory and start over on restart.

use std::sync::Mutex;
use std::sync::atomic::{AtomicI32, Ordering};

use crate::json::{Obj, array};
use crate::time::{HOUR, MINUTE, Micros};

/// Counts events in hourly buckets over the last 24 hours.
#[derive(Default)]
pub struct Window {
    buckets: Mutex<[(i64, i64); 24]>,
}

impl Window {
    pub fn add(&self, now: Micros) {
        let h = now.div_euclid(HOUR);
        let mut b = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        let bucket = &mut b[h.rem_euclid(24) as usize];
        if bucket.0 != h {
            *bucket = (h, 0);
        }
        bucket.1 += 1;
    }

    /// The number of events in the last 24 hours.
    pub fn day(&self, now: Micros) -> i64 {
        let h = now.div_euclid(HOUR);
        let b = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        b.iter().filter(|(hour, _)| *hour > h - 24 && *hour <= h).map(|(_, n)| n).sum()
    }
}

/// Karakeep's answer to the latest check: the HTTP status, 0 if Karakeep was unreachable, -1 if
/// not checked yet.
pub struct Probe(AtomicI32);

impl Default for Probe {
    fn default() -> Probe {
        Probe(AtomicI32::new(-1))
    }
}

impl Probe {
    pub fn set(&self, status: i32) {
        self.0.store(status, Ordering::Relaxed);
    }
    pub fn last(&self) -> i32 {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Default)]
pub struct Stats {
    pub epubs: Window,
    pub feeds: Window,
    pub failures: Window,
    pub karakeep: Probe,
    pub started: Micros,
}

/// The card's JSON.
pub fn card(stats: &Stats, now: Micros) -> String {
    let metric = |k: &str, v: i64| Obj::new().str("k", k).raw("v", &v.to_string()).end();
    let mut obj = Obj::new().raw(
        "metrics",
        &array([
            metric("epub 24 h", stats.epubs.day(now)),
            metric("feeds 24 h", stats.feeds.day(now)),
            metric("errors 24 h", stats.failures.day(now)),
        ]),
    );
    let foot = since(stats.started, now);
    if !foot.is_empty() {
        obj = obj.str("foot", &foot);
    }
    let (status, message) = match stats.karakeep.last() {
        -1 => ("", String::new()), // not checked yet: no verdict
        200..=299 => ("ok", String::new()),
        0 => ("down", "Karakeep is not responding".into()),
        401 | 403 => ("warn", "Karakeep rejects the API token".into()),
        s if s >= 500 => ("down", format!("Karakeep returns an error (HTTP {s})")),
        s => ("warn", format!("Karakeep returns HTTP {s}")),
    };
    if !status.is_empty() {
        obj = obj.str("status", status);
    }
    if !message.is_empty() {
        obj = obj.str("message", &message);
    }
    obj.end()
}

/// A footer saying that the counters started at a restart less than 24 hours ago, otherwise ""
/// (the dashboard then shows its own footer).
fn since(started: Micros, now: Micros) -> String {
    let d = now - started;
    if started == 0 || d >= 24 * HOUR {
        return String::new();
    }
    if d < HOUR {
        return format!("counted since start {} min ago", d / MINUTE);
    }
    format!("counted since start {} h ago", d / HOUR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window() {
        let w = Window::default();
        let mut now = 1_794_825_000 * crate::time::SECOND; // 2026-11-16 10:30 UTC
        w.add(now);
        w.add(now);
        now += 23 * HOUR;
        w.add(now);
        assert_eq!(w.day(now), 3);
        now += HOUR; // the first hour has left the window
        assert_eq!(w.day(now), 1);
        now += 48 * HOUR; // a reused bucket starts over
        w.add(now);
        assert_eq!(w.day(now), 1);
    }
}
