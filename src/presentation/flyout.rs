//! The flyout: a panel that opens above the tray icon on a left click, with a card per
//! limit showing time left, usage against time passed, and what the pace means.
//! It closes when it loses focus or on Escape.

use super::format::{self, percent_label};
use super::render::{self, MUTED, Rgb, SURFACE, TEXT, draw_text, level_accent, rounded_rect, text_width, usage_bar};
use crate::domain::{Level, Pace, SESSION_LENGTH, Usage, WEEK_LENGTH, Window as UsageWindow};
use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use softbuffer::Surface;
use std::fmt::Display;
use std::num::NonZeroU32;
use std::rc::Rc;
use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event_loop::EventLoopWindowTarget;
use tao::platform::windows::WindowBuilderExtWindows;
use tao::window::{Window, WindowBuilder, WindowId};
use tiny_skia::{Color, LineCap, PathBuilder, Pixmap, Stroke, Transform};

/// One limit's card.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    /// `"Session"`, and under it `"5-hour window"`.
    pub label: String,
    pub sub: String,
    /// The verdict pill, `"Ahead of pace"`, and its color; `None` is neutral gray.
    pub pace: String,
    pub tone: Option<Level>,
    pub level: Level,
    /// `"2h 14m"` and `"at 4:30 PM"`.
    pub left: String,
    pub at: String,
    pub percent: f32,
    pub elapsed: Option<f32>,
    /// Under the bar's two ends: when the window started and when it resets.
    pub start: String,
    pub end: String,
    /// One sentence on what the pace means.
    pub note: String,
}

/// A limit beyond the session and week: label, percent, level, `"resets Mon 9:00 AM"`.
#[derive(Debug, Clone, PartialEq)]
pub struct Other {
    pub label: String,
    pub percent: f32,
    pub level: Level,
    pub text: String,
}

/// A promotional credit: `"Projects cloud"`, `"$32.59 left · ends Mon 5:40 PM"`.
#[derive(Debug, Clone, PartialEq)]
pub struct CreditRow {
    pub label: String,
    pub percent: f32,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Content {
    /// `"Updated 4:12 PM"`.
    pub updated: String,
    /// Shown above the cards: signed out, loading, or why the last update failed.
    pub status: Option<String>,
    pub stale: bool,
    pub cards: Vec<Card>,
    pub others: Vec<Other>,
    pub credits: Vec<CreditRow>,
    pub breakdown: Option<String>,
}

impl Card {
    fn new<Tz: TimeZone>(label: &str, sub: &str, w: &UsageWindow, length: TimeDelta, now: DateTime<Utc>, tz: &Tz) -> Self
    where
        Tz::Offset: Display,
    {
        let timing = w.timing(now, length);
        let tone = match timing.map(|t| t.pace) {
            Some(Pace::Under { .. }) => Some(Level::Ok),
            Some(Pace::Ahead { .. }) => Some(w.level().max(Level::Warn)),
            Some(Pace::Limited) => Some(Level::Critical),
            Some(Pace::TooEarly) | None => None,
        };
        // A weekly window's ends are days apart at the same time of day: show the dates.
        let edge = |t: DateTime<Utc>| {
            if length >= TimeDelta::days(1) { format::date(t, tz) } else { format::clock(t, tz) }
        };
        let resets = w.resets_at.filter(|t| *t > now);
        Card {
            label: label.into(),
            sub: sub.into(),
            pace: format::pace_label(w, timing).into(),
            tone,
            level: w.level(),
            left: resets.map_or_else(|| "—".to_string(), |t| format::countdown(now, t)),
            at: match (resets, w.resets_at) {
                (Some(t), _) => format!("at {}", format::when(t, now, tz)),
                (None, Some(_)) => "resetting now".to_string(),
                (None, None) => "starts on next use".to_string(),
            },
            percent: w.percent,
            elapsed: timing.map(|t| t.elapsed),
            start: timing.map(|t| edge(t.start)).unwrap_or_default(),
            end: w.resets_at.map(edge).unwrap_or_default(),
            note: format::pace_note(w, timing, now, tz),
        }
    }
}

impl Content {
    /// Cards for the session and the week, a row for each other limit and credit, and the breakdown.
    pub fn from_usage<Tz: TimeZone>(u: &Usage, now: DateTime<Utc>, tz: &Tz) -> Self
    where
        Tz::Offset: Display,
    {
        let mut c = Content::default();
        if let Some(w) = &u.session {
            c.cards.push(Card::new("Session", "5-hour window", w, SESSION_LENGTH, now, tz));
        }
        if let Some(w) = &u.weekly {
            c.cards.push(Card::new("Week", "All models · 7-day window", w, WEEK_LENGTH, now, tz));
        }
        for l in &u.others {
            let text = match l.window.resets_at.filter(|t| *t > now) {
                Some(t) => format!("resets {}", format::when(t, now, tz)),
                None => "not started".to_string(),
            };
            c.others.push(Other {
                label: format::limit_label(&l.kind),
                percent: l.window.percent,
                level: l.window.level(),
                text,
            });
        }
        for credit in u.credits.iter().filter(|c| !c.ended(now)) {
            let until = format::credit_until(credit, now, tz).map(|u| format!(" · {u}")).unwrap_or_default();
            c.credits.push(CreditRow {
                label: credit.name.clone(),
                percent: credit.percent(),
                text: format!("{} left{until}", format::dollars(credit.remaining_dollars())),
            });
        }
        c.breakdown = format::breakdown_line(&u.breakdown);
        c
    }
}

const WIDTH: f32 = 360.0;
const PAD: f32 = 16.0;
const CARD: Rgb = Rgb(0x23, 0x23, 0x28);
const BORDER: Rgb = Rgb(0x34, 0x34, 0x3b);
const BODY: Rgb = Rgb(0xd4, 0xd4, 0xd8);
/// The refresh button, in logical pixels: x, y, size.
const REFRESH: (f32, f32, f32) = (WIDTH - PAD - 36.0, 14.0, 36.0);

/// A dim background for a level's pill.
fn pill_bg(level: Level) -> Rgb {
    match level {
        Level::Ok => Rgb(0x14, 0x32, 0x1f),
        Level::Warn => Rgb(0x3a, 0x2c, 0x0c),
        Level::Critical => Rgb(0x3f, 0x17, 0x17),
    }
}

/// Split `text` into lines no wider than `max_w` at `size`.
fn wrap(text: &str, size: f32, max_w: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
        if !line.is_empty() && text_width(&candidate, size) > max_w {
            lines.push(std::mem::replace(&mut line, word.to_string()));
        } else {
            line = candidate;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// Lays the flyout out in logical pixels and, given a pixmap, draws it at `scale`.
/// Measuring and drawing share this one path so the window is always the right height.
struct Painter<'a> {
    pm: Option<&'a mut Pixmap>,
    scale: f32,
}

impl Painter<'_> {
    fn text(&mut self, text: &str, x: f32, y: f32, size: f32, color: &Rgb) {
        let s = self.scale;
        if let Some(pm) = self.pm.as_deref_mut() {
            draw_text(pm, text, x * s, y * s, size * s, color);
        }
    }
    fn text_right(&mut self, text: &str, right: f32, y: f32, size: f32, color: &Rgb) {
        let x = right - text_width(text, size);
        self.text(text, x, y, size, color);
    }
    fn round(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, color: &Rgb) {
        let s = self.scale;
        if let Some(pm) = self.pm.as_deref_mut() {
            rounded_rect(pm, x * s, y * s, w * s, h * s, r * s, color, 255);
        }
    }
    fn bar(&mut self, (x, y, w, h): (f32, f32, f32, f32), percent: f32, elapsed: Option<f32>, color: &Rgb) {
        let s = self.scale;
        if let Some(pm) = self.pm.as_deref_mut() {
            usage_bar(pm, (x * s, y * s, w * s, h * s), percent, elapsed, color);
        }
    }
    /// A rounded box with a 1 px border.
    fn panel(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, fill: &Rgb) {
        self.round(x, y, w, h, r, &BORDER);
        self.round(x + 1.0, y + 1.0, w - 2.0, h - 2.0, r - 1.0, fill);
    }
    fn refresh_icon(&mut self, cx: f32, cy: f32, r: f32) {
        let s = self.scale;
        let Some(pm) = self.pm.as_deref_mut() else { return };
        let (cx, cy, r) = (cx * s, cy * s, r * s);
        let mut pb = PathBuilder::new();
        // Three quarters of a circle, from the top clockwise round to the right side's top.
        let steps = 24;
        for i in 0..=steps {
            let a = -std::f32::consts::FRAC_PI_2 * 0.6 + (i as f32 / steps as f32) * std::f32::consts::PI * 1.6;
            let (x, y) = (cx + r * a.sin(), cy - r * a.cos());
            if i == 0 { pb.move_to(x, y) } else { pb.line_to(x, y) }
        }
        // Arrow head at the start of the arc.
        let (hx, hy) = (cx + r * (-0.94f32).sin(), cy - r * (-0.94f32).cos());
        pb.move_to(hx - r * 0.55, hy - r * 0.05);
        pb.line_to(hx, hy);
        pb.line_to(hx + r * 0.05, hy - r * 0.6);
        let stroke = Stroke { width: 1.8 * s, line_cap: LineCap::Round, ..Stroke::default() };
        if let Some(path) = pb.finish() {
            pm.stroke_path(&path, &render::paint(&TEXT, 255), &stroke, Transform::identity(), None);
        }
    }
}

/// Lay out (and, with a pixmap, draw) the flyout. Returns its height in logical pixels.
fn layout(c: &Content, mut p: Painter) -> f32 {
    let (x0, inner) = (PAD, WIDTH - 2.0 * PAD);
    let right = WIDTH - PAD;
    let accent = |level| if c.stale { render::STALE } else { level_accent(level) };

    p.text("Claude usage", x0, 16.0, 16.0, &TEXT);
    p.text(&c.updated, x0, 38.0, 11.5, &MUTED);
    let (bx, by, bs) = REFRESH;
    p.panel(bx, by, bs, bs, 9.0, &CARD);
    p.refresh_icon(bx + bs / 2.0, by + bs / 2.0, 7.0);
    let mut y = 62.0;

    if let Some(status) = &c.status {
        for line in wrap(status, 12.5, inner) {
            p.text(&line, x0, y, 12.5, &MUTED);
            y += 17.0;
        }
        y += 8.0;
    }

    for card in &c.cards {
        let (cx, cw) = (x0 + 14.0, inner - 28.0);
        let notes = wrap(&card.note, 12.5, cw);
        let h = 184.0 + 17.0 * notes.len() as f32;
        p.panel(x0, y, inner, h, 12.0, &CARD);
        let color = accent(card.level);
        let top = y + 14.0;

        p.text(&card.label, cx, top, 13.0, &TEXT);
        p.text(&card.sub, cx, top + 18.0, 11.5, &MUTED);
        let pill_w = text_width(&card.pace, 11.5) + 18.0;
        let (pill_fill, pill_text) = match card.tone.filter(|_| !c.stale) {
            Some(tone) => (pill_bg(tone), level_accent(tone)),
            None => (BORDER, BODY),
        };
        p.round(cx + cw - pill_w, top, pill_w, 22.0, 11.0, &pill_fill);
        p.text(&card.pace, cx + cw - pill_w + 9.0, top + 4.0, 11.5, &pill_text);

        let row = top + 46.0;
        p.text("RESETS IN", cx, row, 10.5, &MUTED);
        p.text(&card.left, cx, row + 13.0, 28.0, &TEXT);
        p.text(&card.at, cx, row + 48.0, 12.0, &BODY);
        p.text_right("USED", cx + cw, row, 10.5, &MUTED);
        p.text_right(&percent_label(card.percent), cx + cw, row + 13.0, 28.0, &color);
        let left_pct = format!("{} left", percent_label(100.0 - card.percent));
        p.text_right(&left_pct, cx + cw, row + 48.0, 12.0, &BODY);

        let bar_y = row + 70.0;
        p.bar((cx, bar_y, cw, 12.0), card.percent, card.elapsed, &color);
        let axis = bar_y + 17.0;
        p.text(&card.start, cx, axis, 11.0, &MUTED);
        p.text_right(&card.end, cx + cw, axis, 11.0, &MUTED);
        if let Some(e) = card.elapsed {
            let now = format!("now · {}% gone", (e * 100.0).round() as i64);
            let nw = text_width(&now, 11.0);
            // Centered under the tick, kept clear of the two ends' labels.
            let lo = cx + text_width(&card.start, 11.0) + 8.0;
            let hi = cx + cw - text_width(&card.end, 11.0) - 8.0 - nw;
            if hi >= lo {
                p.text(&now, (cx + cw * e - nw / 2.0).clamp(lo, hi), axis, 11.0, &TEXT);
            }
        }

        let mut ny = axis + 22.0;
        for line in &notes {
            p.text(line, cx, ny, 12.5, &BODY);
            ny += 17.0;
        }
        y += h + 12.0;
    }

    if !c.others.is_empty() {
        let h = 40.0 + 22.0 * c.others.len() as f32;
        p.panel(x0, y, inner, h, 12.0, &CARD);
        p.text("Other limits", x0 + 14.0, y + 12.0, 12.0, &TEXT);
        let mut ry = y + 34.0;
        for o in &c.others {
            p.text(&o.label, x0 + 14.0, ry, 12.0, &BODY);
            p.bar((x0 + 120.0, ry + 4.0, 70.0, 7.0), o.percent, None, &accent(o.level));
            p.text_right(&format!("{} · {}", percent_label(o.percent), o.text), right - 14.0, ry, 11.5, &MUTED);
            ry += 22.0;
        }
        y += h + 12.0;
    }

    if !c.credits.is_empty() {
        let (cx, cw) = (x0 + 14.0, inner - 28.0);
        let h = 36.0 + 30.0 * c.credits.len() as f32;
        p.panel(x0, y, inner, h, 12.0, &CARD);
        p.text("Bonus credits", cx, y + 12.0, 12.0, &TEXT);
        let mut ry = y + 34.0;
        for credit in &c.credits {
            p.text(&credit.label, cx, ry, 12.0, &BODY);
            p.text_right(&credit.text, cx + cw, ry, 11.5, &MUTED);
            // Always the calm color: plan limits take over when a credit runs out.
            p.bar((cx, ry + 18.0, cw, 5.0), credit.percent, None, &accent(Level::Ok));
            ry += 30.0;
        }
        y += h + 12.0;
    }

    if let Some(b) = &c.breakdown {
        for line in wrap(b, 12.0, inner) {
            p.text(&line, x0, y, 12.0, &MUTED);
            y += 17.0;
        }
        y += 4.0;
    }

    // Legend for the bars.
    if !c.cards.is_empty() {
        let mut lx = x0;
        p.round(lx, y + 4.0, 12.0, 8.0, 2.0, &render::PASSED);
        p.text("Time passed", lx + 18.0, y, 11.0, &MUTED);
        lx += 18.0 + text_width("Time passed", 11.0) + 16.0;
        p.round(lx, y + 5.0, 12.0, 5.0, 2.5, &level_accent(Level::Ok));
        p.text("Used", lx + 18.0, y, 11.0, &MUTED);
        lx += 18.0 + text_width("Used", 11.0) + 16.0;
        p.round(lx + 5.0, y + 2.0, 2.0, 12.0, 0.0, &render::NOW);
        p.text("Now", lx + 14.0, y, 11.0, &MUTED);
        y += 16.0;
    }
    y + PAD
}

/// The flyout's size in logical pixels.
pub fn size(c: &Content) -> (f64, f64) {
    (WIDTH as f64, layout(c, Painter { pm: None, scale: 1.0 }).ceil() as f64)
}

/// Draw the flyout into 0x00RRGGBB pixels at `scale`.
pub fn draw(width: u32, height: u32, scale: f32, c: &Content) -> Vec<u32> {
    let mut pm = Pixmap::new(width.max(1), height.max(1)).expect("non-zero");
    pm.fill(Color::from_rgba8(SURFACE.0, SURFACE.1, SURFACE.2, 255));
    layout(c, Painter { pm: Some(&mut pm), scale });
    render::to_xrgb(&pm)
}

/// Whether a point, in logical pixels, is on the refresh button.
pub fn on_refresh(x: f64, y: f64) -> bool {
    let (bx, by, bs) = REFRESH;
    let (x, y) = (x as f32, y as f32);
    x >= bx && x <= bx + bs && y >= by && y <= by + bs
}

/// Where the tray icon is, in physical pixels: x, y, width, height.
pub type Anchor = (i32, i32, i32, i32);

pub struct Flyout {
    // Drop order: the surface before its window.
    surface: Surface<Rc<Window>, Rc<Window>>,
    window: Rc<Window>,
    content: Content,
    anchor: Anchor,
    /// Last cursor position, in physical pixels.
    cursor: (f64, f64),
}

impl Flyout {
    pub fn open<T: 'static>(target: &EventLoopWindowTarget<T>, anchor: Anchor, content: Content) -> Result<Self> {
        let (w, h) = size(&content);
        let window = WindowBuilder::new()
            .with_title("claude-meter")
            .with_decorations(false)
            .with_resizable(false)
            .with_always_on_top(true)
            .with_skip_taskbar(true)
            .with_inner_size(LogicalSize::new(w, h))
            .with_visible(false)
            .build(target)
            .context("creating the flyout window")?;
        let window = Rc::new(window);
        window.set_outer_position(position(&window, anchor));
        let context = softbuffer::Context::new(window.clone()).map_err(|e| anyhow!("{e}"))?;
        let surface = Surface::new(&context, window.clone()).map_err(|e| anyhow!("{e}"))?;
        let mut flyout = Self { surface, window, content, anchor, cursor: (0.0, 0.0) };
        flyout.redraw();
        flyout.window.set_visible(true);
        flyout.window.set_focus();
        Ok(flyout)
    }

    pub fn id(&self) -> WindowId {
        self.window.id()
    }

    pub fn update(&mut self, content: Content) {
        if content == self.content {
            return;
        }
        let resize = size(&content) != size(&self.content);
        self.content = content;
        if resize {
            let (w, h) = size(&self.content);
            self.window.set_inner_size(LogicalSize::new(w, h));
            // Stay against the taskbar, whichever edge it's on.
            self.window.set_outer_position(position(&self.window, self.anchor));
        }
        self.redraw();
    }

    pub fn is_focused(&self) -> bool {
        self.window.is_focused()
    }

    pub fn set_cursor(&mut self, x: f64, y: f64) {
        self.cursor = (x, y);
    }

    /// Whether the cursor is on the refresh button.
    pub fn cursor_on_refresh(&self) -> bool {
        let s = self.window.scale_factor();
        on_refresh(self.cursor.0 / s, self.cursor.1 / s)
    }

    pub fn redraw(&mut self) {
        let size = self.window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else { return };
        if self.surface.resize(w, h).is_err() {
            return;
        }
        let pixels = draw(w.get(), h.get(), self.window.scale_factor() as f32, &self.content);
        if let Ok(mut buf) = self.surface.buffer_mut() {
            let n = buf.len().min(pixels.len());
            buf[..n].copy_from_slice(&pixels[..n]);
            let _ = buf.present();
        }
    }
}

/// Above the tray icon (below it when the taskbar is at the top), kept on its monitor.
fn position(window: &Window, (ax, ay, aw, ah): Anchor) -> PhysicalPosition<i32> {
    let size = window.outer_size();
    let (w, h) = (size.width as i32, size.height as i32);
    let monitor = window
        .available_monitors()
        .find(|m| {
            let (p, s) = (m.position(), m.size());
            ax >= p.x && ay >= p.y && ax < p.x + s.width as i32 && ay < p.y + s.height as i32
        })
        .or_else(|| window.primary_monitor());
    let Some(m) = monitor else { return PhysicalPosition::new(ax - w / 2, ay - h) };
    let gap = (12.0 * m.scale_factor()) as i32;
    let (mp, ms) = (m.position(), m.size());
    let (mw, mh) = (ms.width as i32, ms.height as i32);
    let x = (ax + aw / 2 - w / 2).clamp(mp.x + gap, (mp.x + mw - w - gap).max(mp.x + gap));
    let below = ay < mp.y + mh / 2;
    let y = if below { ay + ah + gap } else { ay - h - gap };
    PhysicalPosition::new(x, y.clamp(mp.y, (mp.y + mh - h).max(mp.y)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(note: &str) -> Card {
        Card {
            label: "Session".into(),
            sub: "5-hour window".into(),
            pace: "Ahead of pace".into(),
            tone: Some(Level::Warn),
            level: Level::Warn,
            left: "2h 14m".into(),
            at: "at 4:30 PM".into(),
            percent: 72.0,
            elapsed: Some(0.55),
            start: "11:30 AM".into(),
            end: "4:30 PM".into(),
            note: note.into(),
        }
    }

    #[test]
    fn grows_with_its_content() {
        let one = Content { cards: vec![card("Short.")], ..Content::default() };
        let two = Content { cards: vec![card("Short."), card("Short.")], ..Content::default() };
        assert!(size(&two).1 > size(&one).1);
        assert_eq!(size(&one).0, WIDTH as f64);
    }

    #[test]
    fn draws_into_a_buffer_of_its_size() {
        let c = Content {
            updated: "Updated 4:12 PM".into(),
            cards: vec![card("At this rate you hit 100% around 3:52 PM.")],
            ..Content::default()
        };
        let (w, h) = size(&c);
        assert_eq!(draw(w as u32, h as u32, 1.0, &c).len(), (w * h) as usize);
        assert_eq!(draw(w as u32 * 2, h as u32 * 2, 2.0, &c).len(), (w * h * 4.0) as usize);
    }

    #[test]
    fn content_from_usage() {
        use chrono::FixedOffset;
        let t = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc);
        let utc = FixedOffset::east_opt(0).unwrap();
        let now = t("2026-11-23T10:00:00Z"); // a Monday
        let usage = Usage {
            session: Some(UsageWindow { percent: 72.0, resets_at: Some(t("2026-11-23T13:00:00Z")), severity: None }),
            weekly: Some(UsageWindow { percent: 18.0, resets_at: Some(t("2026-11-30T09:00:00Z")), severity: None }),
            ..Usage::default()
        };
        let c = Content::from_usage(&usage, now, &utc);
        let (s, w) = (&c.cards[0], &c.cards[1]);
        assert_eq!(
            (s.left.as_str(), s.at.as_str(), s.start.as_str(), s.end.as_str()),
            ("3h 0m", "at 1:00 PM", "8:00 AM", "1:00 PM")
        );
        assert_eq!((s.pace.as_str(), s.tone), ("Ahead of pace", Some(Level::Warn)));
        // An hour into the week is too early to judge, so the pill stays neutral.
        assert_eq!((w.start.as_str(), w.end.as_str(), w.tone), ("Mon Nov 23", "Mon Nov 30", None));
    }

    #[test]
    fn credits_show_until_they_end() {
        use crate::domain::Credit;
        let t = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc);
        let credit = Credit {
            name: "Projects cloud".into(),
            used_dollars: 67.41,
            limit_dollars: 100.0,
            until: Some(t("2026-12-14T22:40:00Z")),
            renews: false,
        };
        let usage = Usage { credits: vec![credit], ..Usage::default() };
        let before = Content::from_usage(&usage, t("2026-12-14T04:00:00Z"), &Utc);
        assert_eq!(before.credits[0].text, "$32.59 left · ends 10:40 PM");
        let after = Content::from_usage(&usage, t("2026-12-14T23:00:00Z"), &Utc);
        assert!(after.credits.is_empty());
        assert!(size(&before).1 > size(&after).1);
    }

    #[test]
    fn refresh_button_hit_test() {
        let (bx, by, bs) = REFRESH;
        assert!(on_refresh((bx + bs / 2.0) as f64, (by + bs / 2.0) as f64));
        assert!(!on_refresh(10.0, 10.0));
    }

    #[test]
    fn wraps_on_word_boundaries() {
        // Without a font every width is 0 and everything fits on one line.
        let lines = wrap("one two three four", 12.0, 30.0);
        assert!(!lines.is_empty());
        assert_eq!(lines.join(" "), "one two three four");
    }
}
