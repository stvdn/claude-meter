//! Where a window stands against the clock: how much of it has passed, and whether
//! usage at the rate so far runs out before it resets. Pure rules, no I/O.

use super::usage::Window;
use chrono::{DateTime, TimeDelta, Utc};

/// The rolling session window.
pub const SESSION_LENGTH: TimeDelta = TimeDelta::hours(5);
/// The weekly windows (the overall week and per-model weeks).
pub const WEEK_LENGTH: TimeDelta = TimeDelta::days(7);

/// How long a limit's window lasts, from the provider's id for it. `None` when unknown.
pub fn window_length(kind: &str) -> Option<TimeDelta> {
    match kind {
        "session" => Some(SESSION_LENGTH),
        k if k.starts_with("weekly") => Some(WEEK_LENGTH),
        _ => None,
    }
}

/// The verdict for one window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pace {
    /// Too little of the window has passed to project anything.
    TooEarly,
    /// Lasts until the reset; `projected` is the percent used by then at this rate.
    Under { projected: f32 },
    /// Runs out before the reset, at `runs_out`.
    Ahead { runs_out: DateTime<Utc> },
    /// Already at the limit.
    Limited,
}

/// A window measured against the clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timing {
    /// When the window started.
    pub start: DateTime<Utc>,
    /// Share of the window that has passed, 0..=1.
    pub elapsed: f32,
    pub pace: Pace,
}

/// Below this share of the window passed, a projection is mostly noise.
const MIN_ELAPSED: f32 = 0.05;

impl Window {
    /// Measure this window, `length` long, at `now`. `None` when it isn't running:
    /// not started yet, or already reset and waiting for new numbers.
    pub fn timing(&self, now: DateTime<Utc>, length: TimeDelta) -> Option<Timing> {
        let resets_at = self.resets_at.filter(|t| *t > now)?;
        let start = resets_at - length;
        let total = length.num_seconds().max(1) as f32;
        let passed = (now - start).num_seconds().clamp(0, length.num_seconds()) as f32;
        let elapsed = passed / total;
        let pace = if self.percent >= 100.0 {
            Pace::Limited
        } else if elapsed < MIN_ELAPSED || passed <= 0.0 {
            Pace::TooEarly
        } else if self.percent <= 0.0 {
            Pace::Under { projected: 0.0 }
        } else {
            let rate = self.percent / passed; // percent per second
            // A tiny rate projects past what a TimeDelta can hold: that's "lasts", not a crash.
            let to_full = TimeDelta::try_seconds(((100.0 - self.percent) / rate).ceil() as i64);
            match to_full.and_then(|d| now.checked_add_signed(d)) {
                Some(runs_out) if runs_out < resets_at => Pace::Ahead { runs_out },
                _ => Pace::Under { projected: (self.percent / elapsed).min(100.0) },
            }
        };
        Some(Timing { start, elapsed, pace })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn session(percent: f32, resets_at: &str) -> Window {
        Window { percent, resets_at: Some(t(resets_at)), severity: None }
    }

    #[test]
    fn lengths_by_kind() {
        assert_eq!(window_length("session"), Some(SESSION_LENGTH));
        assert_eq!(window_length("weekly_all"), Some(WEEK_LENGTH));
        assert_eq!(window_length("weekly_opus"), Some(WEEK_LENGTH));
        assert_eq!(window_length("monthly_api"), None);
    }

    #[test]
    fn not_started_has_no_timing() {
        assert_eq!(Window::default().timing(t("2026-11-23T10:00:00Z"), SESSION_LENGTH), None);
    }

    #[test]
    fn elapsed_share_and_start() {
        // Resets at 15:00, so it started at 10:00; at 12:30 half has passed.
        let w = session(20.0, "2026-11-23T15:00:00Z");
        let timing = w.timing(t("2026-11-23T12:30:00Z"), SESSION_LENGTH).unwrap();
        assert_eq!(timing.start, t("2026-11-23T10:00:00Z"));
        assert!((timing.elapsed - 0.5).abs() < 1e-6);
        assert_eq!(timing.pace, Pace::Under { projected: 40.0 });
    }

    #[test]
    fn ahead_projects_the_run_out_time() {
        // 60% used in 2.5 of 5 hours: 24%/h, so the last 40% takes 1h40m.
        let w = session(60.0, "2026-11-23T15:00:00Z");
        let timing = w.timing(t("2026-11-23T12:30:00Z"), SESSION_LENGTH).unwrap();
        assert_eq!(timing.pace, Pace::Ahead { runs_out: t("2026-11-23T14:10:00Z") });
    }

    #[test]
    fn exactly_on_pace_lasts_until_the_reset() {
        let w = session(50.0, "2026-11-23T15:00:00Z");
        assert_eq!(w.timing(t("2026-11-23T12:30:00Z"), SESSION_LENGTH).unwrap().pace, Pace::Under { projected: 100.0 });
    }

    #[test]
    fn limited_and_too_early() {
        let now = t("2026-11-23T12:30:00Z");
        assert_eq!(session(100.0, "2026-11-23T15:00:00Z").timing(now, SESSION_LENGTH).unwrap().pace, Pace::Limited);
        // Ten minutes into the window: too early to tell.
        let early = session(30.0, "2026-11-23T17:20:00Z").timing(now, SESSION_LENGTH).unwrap();
        assert_eq!(early.pace, Pace::TooEarly);
        assert_eq!(
            session(0.0, "2026-11-23T15:00:00Z").timing(now, SESSION_LENGTH).unwrap().pace,
            Pace::Under { projected: 0.0 }
        );
    }

    #[test]
    fn a_tiny_rate_does_not_overflow() {
        let w = session(1e-30, "2026-11-23T15:00:00Z");
        let pace = w.timing(t("2026-11-23T12:30:00Z"), SESSION_LENGTH).unwrap().pace;
        assert!(matches!(pace, Pace::Under { .. }));
    }

    #[test]
    fn a_window_past_its_reset_has_no_timing() {
        // Old numbers, read after the reset: their pace means nothing any more.
        let w = session(100.0, "2026-11-23T12:00:00Z");
        assert_eq!(w.timing(t("2026-11-23T12:30:00Z"), SESSION_LENGTH), None);
    }
}
