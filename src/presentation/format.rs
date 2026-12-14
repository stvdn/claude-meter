//! Text shown to the person: percentages, countdowns, tooltip and menu lines.
//! Pure functions, generic over the timezone so tests can pin one.

use crate::domain::{Credit, Pace, SESSION_LENGTH, Share, Timing, Usage, WEEK_LENGTH, Window};
use chrono::{DateTime, TimeZone, Utc};
use std::fmt::Display;

/// `42.4` -> `"42%"`. Clamped at 0 so a stray negative never shows.
pub fn percent_label(percent: f32) -> String {
    format!("{}%", percent.max(0.0).round() as i64)
}

/// `weekly_opus` -> `"Week · Opus"`, `monthly_api` -> `"Monthly Api"`.
pub fn limit_label(kind: &str) -> String {
    let title = |s: &str| {
        s.split('_')
            .filter(|w| !w.is_empty())
            .map(|w| {
                let mut c = w.chars();
                c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    match kind {
        "session" => "Session".into(),
        "weekly_all" => "Week".into(),
        k => match k.strip_prefix("weekly_") {
            Some(rest) => format!("Week · {}", title(rest)),
            None => title(k),
        },
    }
}

/// Time left until `resets_at`, rounded up to the minute: `"2h 14m"`, `"38m"`, `"3d 4h"`.
pub fn countdown(now: DateTime<Utc>, resets_at: DateTime<Utc>) -> String {
    let secs = (resets_at - now).num_seconds();
    if secs <= 0 {
        return "now".to_string();
    }
    let mins = (secs + 59) / 60;
    let (days, hours, minutes) = (mins / 1440, (mins % 1440) / 60, mins % 60);
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

/// Weekday and clock time in `tz`: `"Mon 9:00 AM"`.
pub fn weekday_time<Tz: TimeZone>(t: DateTime<Utc>, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    t.with_timezone(tz).format("%a %-I:%M %p").to_string()
}

/// Clock time in `tz`: `"4:30 PM"`.
pub fn clock<Tz: TimeZone>(t: DateTime<Utc>, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    t.with_timezone(tz).format("%-I:%M %p").to_string()
}

/// Weekday and date in `tz`: `"Mon Nov 30"`.
pub fn date<Tz: TimeZone>(t: DateTime<Utc>, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    t.with_timezone(tz).format("%a %b %-d").to_string()
}

/// A moment as a person would say it: `"4:30 PM"` within the day, `"Mon 9:00 AM"` further out.
pub fn when<Tz: TimeZone>(t: DateTime<Utc>, now: DateTime<Utc>, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    if (t - now).num_hours() >= 20 { weekday_time(t, tz) } else { clock(t, tz) }
}

/// Time left and the reset moment: `"2h 14m left (4:30 PM)"`.
pub fn left_line<Tz: TimeZone>(w: &Window, now: DateTime<Utc>, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    match w.resets_at {
        None => "Not started".to_string(),
        Some(t) if t <= now => "Resetting now".to_string(),
        Some(t) => format!("{} left ({})", countdown(now, t), when(t, now, tz)),
    }
}

/// The session and the overall week measured against the clock.
pub fn session_timing(usage: &Usage, now: DateTime<Utc>) -> Option<Timing> {
    usage.session.as_ref()?.timing(now, SESSION_LENGTH)
}
pub fn week_timing(usage: &Usage, now: DateTime<Utc>) -> Option<Timing> {
    usage.weekly.as_ref()?.timing(now, WEEK_LENGTH)
}

/// A warning about the pace, only when there is one: `"Ahead of pace: limit ~3:52 PM"`.
pub fn pace_line<Tz: TimeZone>(timing: Option<Timing>, now: DateTime<Utc>, tz: &Tz) -> Option<String>
where
    Tz::Offset: Display,
{
    match timing?.pace {
        Pace::Ahead { runs_out } => Some(format!("Ahead of pace: limit ~{}", when(runs_out, now, tz))),
        Pace::Limited => Some("Limit reached: wait for the reset".to_string()),
        Pace::TooEarly | Pace::Under { .. } => None,
    }
}

/// Short verdict for a pill: `"Ahead of pace"`.
pub fn pace_label(w: &Window, timing: Option<Timing>) -> &'static str {
    match timing.map(|t| t.pace) {
        None if w.resets_at.is_some() => "Resetting",
        None => "Not started",
        Some(Pace::TooEarly) => "Too early to tell",
        Some(Pace::Under { .. }) => "Under pace",
        Some(Pace::Ahead { .. }) => "Ahead of pace",
        Some(Pace::Limited) => "Limit reached",
    }
}

/// One plain sentence on what the pace means for this window.
pub fn pace_note<Tz: TimeZone>(w: &Window, timing: Option<Timing>, now: DateTime<Utc>, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    let Some(timing) = timing else {
        return match w.resets_at {
            Some(_) => "This window has reset. Waiting for new numbers.".to_string(),
            None => "Starts when you next use Claude.".to_string(),
        };
    };
    let resets_at = w.resets_at.unwrap_or(now);
    match timing.pace {
        Pace::TooEarly => "Too early in the window to project a pace.".to_string(),
        Pace::Under { projected } => {
            format!("At this rate you finish the window around {}.", percent_label(projected))
        }
        Pace::Ahead { runs_out } => format!(
            "At this rate you hit 100% around {}, {} before the reset.",
            when(runs_out, now, tz),
            countdown(runs_out, resets_at)
        ),
        Pace::Limited => {
            format!("You've used all of this limit. It resets at {}, in {}.", when(resets_at, now, tz), countdown(now, resets_at))
        }
    }
}

/// Tray tooltip text (Windows caps tooltips at 127 characters, this stays under).
pub fn tooltip<Tz: TimeZone>(usage: &Usage, now: DateTime<Utc>, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    tooltip_within(usage, now, tz, 127)
}

/// Tooltip text in at most `max` characters, leaving room for lines the caller adds.
pub fn tooltip_within<Tz: TimeZone>(usage: &Usage, now: DateTime<Utc>, tz: &Tz, max: usize) -> String
where
    Tz::Offset: Display,
{
    // Each line with its priority: when they don't all fit in `max` characters, the
    // least important go first (other limits, then the week's pace, then the session's).
    let mut lines: Vec<(String, u8)> = Vec::new();
    if let Some(w) = &usage.session {
        lines.push((window_line("Session", w, now, tz), 0));
        lines.extend(pace_line(session_timing(usage, now), now, tz).map(|l| (l, 1)));
    }
    if let Some(w) = &usage.weekly {
        lines.push((window_line("Week", w, now, tz), 0));
        lines.extend(pace_line(week_timing(usage, now), now, tz).map(|l| (l, 2)));
    }
    for l in &usage.others {
        lines.push((format!("{} {}", limit_label(&l.kind), percent_label(l.window.percent)), 3));
    }
    let len = |lines: &[(String, u8)]| lines.iter().map(|(s, _)| s.chars().count() + 1).sum::<usize>();
    while len(&lines) > max + 1 {
        let Some(i) = (0..lines.len()).max_by_key(|&i| lines[i].1).filter(|&i| lines[i].1 > 0) else { break };
        lines.remove(i);
    }
    if lines.is_empty() {
        return "No usage data".to_string();
    }
    let text = lines.into_iter().map(|(s, _)| s).collect::<Vec<_>>().join("\n");
    if text.chars().count() > max { text.chars().take(max.saturating_sub(1)).collect::<String>() + "…" } else { text }
}

/// Menu line for one window: `"Session 72% · 2h 14m left (4:30 PM)"`.
pub fn window_line<Tz: TimeZone>(label: &str, w: &Window, now: DateTime<Utc>, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    format!("{label} {} · {}", percent_label(w.percent), left_line(w, now, tz))
}

/// The compact badge's one line: `"2h 14m | 72% wk 61%"`, or `"Back at 4:30 PM  36m"` at the limit.
pub fn compact_line<Tz: TimeZone>(usage: &Usage, now: DateTime<Utc>, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    if let Some(t) = usage.blocked_until(now) {
        return format!("Back at {}  {}", when(t, now, tz), countdown(now, t));
    }
    let Some(s) = &usage.session else {
        return usage.weekly.as_ref().map_or_else(String::new, |w| format!("wk {}", percent_label(w.percent)));
    };
    let week = usage.weekly.as_ref().map(|w| format!("  wk {}", percent_label(w.percent))).unwrap_or_default();
    match s.resets_at.filter(|t| *t > now) {
        Some(t) => format!("{}  |  {}{week}", countdown(now, t), percent_label(s.percent)),
        None => format!("{}{week}", percent_label(s.percent)),
    }
}

/// A badge row's countdown and the line under its bar, and whether that line is a warning:
/// `("2h 14m left", "Hits limit ~3:52 PM · resets 4:30 PM", true)`.
pub fn badge_texts<Tz: TimeZone>(w: &Window, timing: Option<Timing>, now: DateTime<Utc>, tz: &Tz) -> (String, String, bool)
where
    Tz::Offset: Display,
{
    let Some(t) = w.resets_at.filter(|t| *t > now) else {
        let (left, sub) = match w.resets_at {
            Some(_) => ("Resetting", "Waiting for new numbers"),
            None => ("Not started", "Starts when you next use Claude"),
        };
        return (left.to_string(), sub.to_string(), false);
    };
    let left = format!("{} left", countdown(now, t));
    match timing.map(|t| t.pace) {
        Some(Pace::Limited) => (left, format!("Limit reached · resets {}", when(t, now, tz)), true),
        Some(Pace::Ahead { runs_out }) => {
            (left, format!("Hits limit ~{} · resets {}", when(runs_out, now, tz), when(t, now, tz)), true)
        }
        _ => (left, format!("Resets {}", when(t, now, tz)), false),
    }
}

/// `32.59` -> `"$32.59"`, `100.0` -> `"$100"`.
pub fn dollars(amount: f64) -> String {
    let cents = (amount * 100.0).round() as i64;
    if cents % 100 == 0 { format!("${}", cents / 100) } else { format!("${}.{:02}", cents / 100, cents % 100) }
}

/// When a credit's unused part goes: `"ends Mon 5:40 PM"`, or `"renews Sun Dec 20"` further out.
pub fn credit_until<Tz: TimeZone>(c: &Credit, now: DateTime<Utc>, tz: &Tz) -> Option<String>
where
    Tz::Offset: Display,
{
    let t = c.until?;
    let verb = if c.renews { "renews" } else { "ends" };
    Some(match (t - now).num_days() {
        _ if t <= now => format!("{verb} now"),
        // A weekday alone would be ambiguous from here on.
        6.. => format!("{verb} {}", date(t, tz)),
        _ => format!("{verb} {}", when(t, now, tz)),
    })
}

/// Menu line for a credit: `"Projects cloud credit 67% · $32.59 left · ends Mon 5:40 PM"`.
pub fn credit_line<Tz: TimeZone>(c: &Credit, now: DateTime<Utc>, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    let until = credit_until(c, now, tz).map(|u| format!(" · {u}")).unwrap_or_default();
    format!("{} credit {} · {} left{until}", c.name, percent_label(c.percent()), dollars(c.remaining_dollars()))
}

/// `"This week: Claude Code 88% · Cowork 12%"`, or `None` when there's nothing to show.
pub fn breakdown_line(shares: &[Share]) -> Option<String> {
    if shares.is_empty() {
        return None;
    }
    let parts: Vec<String> = shares.iter().map(|s| format!("{} {}%", s.name, s.percent)).collect();
    Some(format!("This week: {}", parts.join(" · ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::Limit;
    use chrono::FixedOffset;

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn percent_rounds_and_clamps() {
        assert_eq!(percent_label(42.4), "42%");
        assert_eq!(percent_label(42.5), "43%");
        assert_eq!(percent_label(-3.0), "0%");
    }

    #[test]
    fn countdown_formats() {
        let now = t("2026-11-23T10:00:00Z");
        assert_eq!(countdown(now, t("2026-11-23T12:14:00Z")), "2h 14m");
        assert_eq!(countdown(now, t("2026-11-23T10:37:01Z")), "38m"); // rounds up
        assert_eq!(countdown(now, t("2026-11-26T14:00:00Z")), "3d 4h");
        assert_eq!(countdown(now, t("2026-11-23T09:00:00Z")), "now");
    }

    #[test]
    fn left_and_pace_lines() {
        let now = t("2026-11-23T10:00:00Z"); // a Monday
        let utc = FixedOffset::east_opt(0).unwrap();
        let session = Window { percent: 42.0, resets_at: Some(t("2026-11-23T12:14:00Z")), severity: None };
        let week = Window { percent: 18.0, resets_at: Some(t("2026-11-30T09:00:00Z")), severity: None };
        assert_eq!(left_line(&session, now, &utc), "2h 14m left (12:14 PM)");
        assert_eq!(left_line(&week, now, &utc), "6d 23h left (Mon 9:00 AM)");
        assert_eq!(left_line(&Window::default(), now, &utc), "Not started");
        // 72% used 2h into the 5-hour window: runs out after about 47 more minutes.
        let hot = Window { percent: 72.0, resets_at: Some(t("2026-11-23T13:00:00Z")), severity: None };
        let timing = hot.timing(now, SESSION_LENGTH);
        assert_eq!(pace_line(timing, now, &utc).unwrap(), "Ahead of pace: limit ~10:46 AM");
        assert_eq!(pace_label(&hot, timing), "Ahead of pace");
        assert_eq!(pace_note(&hot, timing, now, &utc), "At this rate you hit 100% around 10:46 AM, 2h 14m before the reset.");
        let calm = session.timing(now, SESSION_LENGTH);
        assert_eq!(pace_line(calm, now, &utc), None);
        assert_eq!(pace_note(&session, calm, now, &utc), "At this rate you finish the window around 76%.");
    }

    #[test]
    fn badge_lines() {
        let now = t("2026-11-23T10:00:00Z");
        let utc = FixedOffset::east_opt(0).unwrap();
        let hot = Window { percent: 72.0, resets_at: Some(t("2026-11-23T13:00:00Z")), severity: None };
        let texts = badge_texts(&hot, hot.timing(now, SESSION_LENGTH), now, &utc);
        assert_eq!(texts, ("3h 0m left".into(), "Hits limit ~10:46 AM · resets 1:00 PM".into(), true));
        let week = Window { percent: 18.0, resets_at: Some(t("2026-11-30T09:00:00Z")), severity: None };
        let texts = badge_texts(&week, week.timing(now, WEEK_LENGTH), now, &utc);
        assert_eq!(texts, ("6d 23h left".into(), "Resets Mon 9:00 AM".into(), false));
        assert_eq!(badge_texts(&Window::default(), None, now, &utc).0, "Not started");
    }

    #[test]
    fn compact_lines() {
        let now = t("2026-11-23T10:00:00Z");
        let utc = FixedOffset::east_opt(0).unwrap();
        let mut usage = Usage {
            session: Some(Window { percent: 72.0, resets_at: Some(t("2026-11-23T12:14:00Z")), severity: None }),
            weekly: Some(Window { percent: 61.0, ..Window::default() }),
            ..Usage::default()
        };
        assert_eq!(compact_line(&usage, now, &utc), "2h 14m  |  72%  wk 61%");
        usage.session.as_mut().unwrap().percent = 100.0;
        assert_eq!(compact_line(&usage, now, &utc), "Back at 12:14 PM  2h 14m");
        // The week is used up too: the session's reset doesn't bring Claude back.
        usage.weekly = Some(Window { percent: 100.0, resets_at: Some(t("2026-11-26T18:00:00Z")), severity: None });
        assert_eq!(compact_line(&usage, now, &utc), "Back at Thu 6:00 PM  3d 8h");
    }

    #[test]
    fn a_window_past_its_reset_says_so_everywhere() {
        let now = t("2026-11-23T10:00:00Z");
        let utc = FixedOffset::east_opt(0).unwrap();
        let w = Window { percent: 100.0, resets_at: Some(t("2026-11-23T09:59:00Z")), severity: None };
        let timing = w.timing(now, SESSION_LENGTH);
        assert_eq!(pace_label(&w, timing), "Resetting");
        assert_eq!(pace_line(timing, now, &utc), None);
        assert_eq!(pace_note(&w, timing, now, &utc), "This window has reset. Waiting for new numbers.");
        assert_eq!(badge_texts(&w, timing, now, &utc), ("Resetting".into(), "Waiting for new numbers".into(), false));
    }

    #[test]
    fn tooltip_lists_both_windows() {
        let now = t("2026-11-23T10:00:00Z");
        let utc = FixedOffset::east_opt(0).unwrap();
        let usage = Usage {
            session: Some(Window { percent: 42.0, resets_at: Some(t("2026-11-23T12:14:00Z")), severity: None }),
            weekly: Some(Window { percent: 18.0, resets_at: Some(t("2026-11-30T09:00:00Z")), severity: None }),
            ..Usage::default()
        };
        assert_eq!(tooltip(&usage, now, &utc), "Session 42% · 2h 14m left (12:14 PM)\nWeek 18% · 6d 23h left (Mon 9:00 AM)");
    }

    #[test]
    fn tooltip_adds_other_limits_that_fit() {
        let now = t("2026-11-23T10:00:00Z");
        let utc = FixedOffset::east_opt(0).unwrap();
        let mut usage = Usage { session: Some(Window { percent: 42.0, ..Window::default() }), ..Usage::default() };
        usage.others.push(Limit { kind: "weekly_opus".into(), window: Window { percent: 7.0, ..Window::default() } });
        assert_eq!(tooltip(&usage, now, &utc), "Session 42% · Not started\nWeek · Opus 7%");
        for _ in 0..20 {
            usage.others.push(usage.others[0].clone());
        }
        assert!(tooltip(&usage, now, &utc).chars().count() <= 127);
    }

    #[test]
    fn tooltip_within_a_smaller_budget_keeps_the_window_lines() {
        let now = t("2026-12-07T14:16:00Z");
        let utc = FixedOffset::east_opt(0).unwrap();
        let usage = Usage {
            session: Some(Window { percent: 72.0, resets_at: Some(t("2026-12-07T16:30:00Z")), severity: None }),
            weekly: Some(Window { percent: 61.0, resets_at: Some(t("2026-12-10T18:00:00Z")), severity: None }),
            ..Usage::default()
        };
        let text = tooltip_within(&usage, now, &utc, 80);
        assert_eq!(text, "Session 72% · 2h 14m left (4:30 PM)\nWeek 61% · 3d 3h left (Thu 6:00 PM)");
    }

    #[test]
    fn tooltip_drops_the_weeks_pace_line_first() {
        let now = t("2026-12-07T14:16:00Z");
        let utc = FixedOffset::east_opt(0).unwrap();
        let usage = Usage {
            session: Some(Window { percent: 72.0, resets_at: Some(t("2026-12-07T16:30:00Z")), severity: None }),
            weekly: Some(Window { percent: 61.0, resets_at: Some(t("2026-12-10T18:00:00Z")), severity: None }),
            ..Usage::default()
        };
        assert_eq!(
            tooltip(&usage, now, &utc),
            "Session 72% · 2h 14m left (4:30 PM)\nAhead of pace: limit ~3:20 PM\nWeek 61% · 3d 3h left (Thu 6:00 PM)"
        );
    }

    #[test]
    fn limit_labels() {
        assert_eq!(limit_label("session"), "Session");
        assert_eq!(limit_label("weekly_all"), "Week");
        assert_eq!(limit_label("weekly_opus"), "Week · Opus");
        assert_eq!(limit_label("weekly_claude_code"), "Week · Claude Code");
        assert_eq!(limit_label("monthly_api"), "Monthly Api");
    }

    #[test]
    fn credit_lines() {
        let now = t("2026-12-14T04:00:00Z"); // a Monday
        let utc = FixedOffset::east_opt(0).unwrap();
        let mut c = Credit {
            name: "Projects cloud".into(),
            used_dollars: 67.409714,
            limit_dollars: 100.0,
            until: Some(t("2026-12-14T22:40:13Z")),
            renews: false,
        };
        assert_eq!(credit_line(&c, now, &utc), "Projects cloud credit 67% · $32.59 left · ends 10:40 PM");
        c.until = Some(t("2026-12-20T19:00:00Z"));
        c.renews = true;
        assert_eq!(credit_until(&c, now, &utc).unwrap(), "renews Sun Dec 20");
        assert_eq!(credit_until(&c, t("2026-12-20T19:00:00Z"), &utc).unwrap(), "renews now");
        c.until = None;
        assert_eq!(credit_line(&c, now, &utc), "Projects cloud credit 67% · $32.59 left");
        assert_eq!((dollars(100.0), dollars(0.05), dollars(1.999)), ("$100".into(), "$0.05".into(), "$2".into()));
    }

    #[test]
    fn breakdown_lines() {
        let shares = vec![Share { name: "Claude Code".into(), percent: 88 }, Share { name: "Cowork".into(), percent: 12 }];
        assert_eq!(breakdown_line(&shares).unwrap(), "This week: Claude Code 88% · Cowork 12%");
        assert_eq!(breakdown_line(&[]), None);
    }
}
