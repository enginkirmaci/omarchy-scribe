//! How much has been dictated (T28), measured from the local history.
//!
//! The account endpoint cannot answer this: it reports character credits,
//! which is text-to-speech billing, while Scribe is billed per audio hour.
//! The history already stores one duration per finished dictation, so the
//! honest answer is a local sum — no network call, no key, no cache, and it
//! works offline and with `history = false` (it then reports nothing, because
//! there is nothing written to measure).
//!
//! The month window is UTC, the clock the stored timestamps use; a reader in
//! another timezone sees their month start a few hours off, which is why the
//! CLI says "this month (UTC)".

use serde::Serialize;

use crate::history::{Entry, month_start};

/// Dictations and audio length in one window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Window {
    pub dictations: usize,
    /// Total audio, in milliseconds.
    pub duration_ms: u64,
}

impl Window {
    fn add(&mut self, entry: &Entry) {
        self.dictations += 1;
        self.duration_ms = self.duration_ms.saturating_add(entry.duration_ms);
    }
}

/// This month and all time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    pub month: Window,
    pub all: Window,
}

impl Report {
    /// Sum `entries`, counting into `month` those that ended at or after the
    /// first instant of `now`'s month.
    pub fn from_entries(entries: &[Entry], now_ms: u64) -> Self {
        let start = month_start(now_ms);
        let mut report = Self::default();
        for entry in entries {
            report.all.add(entry);
            if entry.ended_at >= start {
                report.month.add(entry);
            }
        }
        report
    }

    /// Two lines for the human CLI.
    pub fn render(&self) -> String {
        format!(
            "this month (UTC): {}\nall time:         {}",
            describe(self.month),
            describe(self.all)
        )
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}

fn describe(window: Window) -> String {
    if window.dictations == 0 {
        return "no dictations yet".to_string();
    }
    format!(
        "{} in {}",
        span(window.duration_ms),
        takes(window.dictations)
    )
}

/// `1 h 12 min`, `2 min 14 s`, `48 s`. Seconds are dropped once there is an
/// hour to read, and a whole minute is not written as `2 min 0 s`.
pub fn span(duration_ms: u64) -> String {
    let total = duration_ms / 1_000;
    if total < 60 {
        return format!("{total} s");
    }
    let minutes = total / 60;
    let seconds = total % 60;
    if minutes < 60 {
        return if seconds == 0 {
            format!("{minutes} min")
        } else {
            format!("{minutes} min {seconds} s")
        };
    }
    let hours = minutes / 60;
    let minutes = minutes % 60;
    if minutes == 0 {
        format!("{hours} h")
    } else {
        format!("{hours} h {minutes} min")
    }
}

fn takes(dictations: usize) -> String {
    if dictations == 1 {
        "1 take".to_string()
    } else {
        format!("{dictations} takes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn entry(ended_at: u64, seconds: u64) -> Entry {
        Entry::finished(
            "scribe_v3_live",
            "tr",
            "merhaba",
            Duration::from_secs(seconds),
            ended_at,
        )
    }

    // 2026-12-11T09:00:00Z, mid-month.
    const NOW: u64 = 1_796_979_600_000;

    #[test]
    fn the_month_window_starts_at_the_utc_month() {
        let start = month_start(NOW);
        assert_eq!(crate::history::format_timestamp(start), "2026-12-01 00:00");
        assert_eq!(month_start(start), start);
        assert_eq!(
            crate::history::format_timestamp(month_start(start - 1)),
            "2026-11-01 00:00"
        );
    }

    #[test]
    fn only_entries_after_the_month_start_count_into_the_month() {
        let start = month_start(NOW);
        let entries = [entry(start - 1_000, 1), entry(start, 2), entry(NOW, 3)];
        let report = Report::from_entries(&entries, NOW);
        assert_eq!(
            report.month,
            Window {
                dictations: 2,
                duration_ms: 5_000
            }
        );
        assert_eq!(
            report.all,
            Window {
                dictations: 3,
                duration_ms: 6_000
            }
        );
    }

    #[test]
    fn an_empty_history_has_no_dictations() {
        let report = Report::from_entries(&[], NOW);
        assert_eq!(report.month, Window::default());
        assert_eq!(report.all, Window::default());
        assert!(report.render().contains("no dictations yet"));
    }

    #[test]
    fn spans_read_like_a_clock() {
        assert_eq!(span(0), "0 s");
        assert_eq!(span(48_000), "48 s");
        assert_eq!(span(120_000), "2 min");
        assert_eq!(span(134_000), "2 min 14 s");
        assert_eq!(span(3_600_000), "1 h");
        assert_eq!(span(4_320_000), "1 h 12 min");
        assert_eq!(span(4_330_000), "1 h 12 min");
    }

    #[test]
    fn takes_are_counted_in_words() {
        assert_eq!(takes(1), "1 take");
        assert_eq!(takes(0), "0 takes");
        assert_eq!(takes(12), "12 takes");
    }

    #[test]
    fn json_carries_both_windows() {
        let report = Report::from_entries(&[entry(NOW, 90)], NOW);
        let json = report.to_json().unwrap();
        assert_eq!(
            json,
            "{\n  \"month\": {\n    \"dictations\": 1,\n    \"duration_ms\": 90000\n  },\n  \"all\": {\n    \"dictations\": 1,\n    \"duration_ms\": 90000\n  }\n}"
        );
    }
}
