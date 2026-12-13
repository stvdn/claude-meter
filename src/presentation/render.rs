//! Drawing for the tray icon and the floating badge, in plain RGBA pixel buffers.
//!
//! Text uses a font that ships with Windows (Segoe UI), read from disk once, so the
//! binary carries no font. If no font can be loaded the pictures still draw, without text.

use super::format::percent_label;
use crate::domain::{Level, Usage};
use ab_glyph::{Font, FontVec, PxScale, ScaleFont, point};
use std::sync::OnceLock;
use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform};

/// What the tray icon should say right now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum IconState {
    /// Fresh numbers: session percent on a background colored by the worst limit,
    /// with the weekly percent as a bar along the bottom.
    Usage { session: f32, weekly: Option<f32>, level: Level },
    /// Last known numbers, but the latest update failed: same picture in gray.
    Stale { session: f32, weekly: Option<f32> },
    /// Still loading.
    Loading,
    /// Signed out: needs the sign-in window.
    SignedOut,
}

impl IconState {
    pub fn from_usage(u: &Usage, stale: bool) -> Self {
        let session = u.session.as_ref().map_or(0.0, |w| w.percent);
        let weekly = u.weekly.as_ref().map(|w| w.percent);
        if stale { IconState::Stale { session, weekly } } else { IconState::Usage { session, weekly, level: u.level() } }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgb(pub u8, pub u8, pub u8);

pub fn level_color(level: Level) -> Rgb {
    match level {
        Level::Ok => Rgb(0x2f, 0x8f, 0x5b),
        Level::Warn => Rgb(0xd0, 0x8a, 0x16),
        Level::Critical => Rgb(0xd0, 0x45, 0x3a),
    }
}

/// Level colors bright enough to read on the dark badge and flyout.
pub(super) fn level_accent(level: Level) -> Rgb {
    match level {
        Level::Ok => Rgb(0x4a, 0xde, 0x80),
        Level::Warn => Rgb(0xfb, 0xbf, 0x24),
        Level::Critical => Rgb(0xf8, 0x71, 0x71),
    }
}

const GRAY: Rgb = Rgb(0x6b, 0x6b, 0x6b);
const WHITE: Rgb = Rgb(0xff, 0xff, 0xff);
pub(super) const SURFACE: Rgb = Rgb(0x1b, 0x1b, 0x1f);
pub(super) const TEXT: Rgb = Rgb(0xf4, 0xf4, 0xf5);
pub(super) const MUTED: Rgb = Rgb(0xa1, 0xa1, 0xaa);
pub(super) const STALE: Rgb = Rgb(0x8a, 0x8a, 0x93);
/// The empty part of a bar, and the part of it that stands for time already passed.
pub(super) const TRACK: Rgb = Rgb(0x34, 0x34, 0x3b);
pub(super) const PASSED: Rgb = Rgb(0x68, 0x68, 0x72);
pub(super) const NOW: Rgb = Rgb(0xfa, 0xfa, 0xfa);

fn font() -> Option<&'static FontVec> {
    static FONT: OnceLock<Option<FontVec>> = OnceLock::new();
    FONT.get_or_init(|| {
        let dir = std::env::var_os("WINDIR").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
        ["seguisb.ttf", "segoeuib.ttf", "segoeui.ttf", "arialbd.ttf", "arial.ttf"]
            .iter()
            .find_map(|f| std::fs::read(dir.join("Fonts").join(f)).ok().and_then(|b| FontVec::try_from_vec(b).ok()))
    })
    .as_ref()
}

pub(super) fn paint(c: &Rgb, alpha: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(Color::from_rgba8(c.0, c.1, c.2, alpha));
    p.anti_alias = true;
    p
}

#[allow(clippy::too_many_arguments, reason = "plain geometry, like the other drawing helpers")]
pub(super) fn rounded_rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: &Rgb, alpha: u8) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let r = r.min(w / 2.0).min(h / 2.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    if let Some(path) = pb.finish() {
        pm.fill_path(&path, &paint(color, alpha), FillRule::Winding, Transform::identity(), None);
    }
}

pub(super) fn rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, color: &Rgb, alpha: u8) {
    if let Some(r) = Rect::from_xywh(x, y, w, h) {
        pm.fill_rect(r, &paint(color, alpha), Transform::identity(), None);
    }
}

/// Width in pixels of `text` at `size` px.
pub(super) fn text_width(text: &str, size: f32) -> f32 {
    let Some(f) = font() else { return 0.0 };
    let sf = f.as_scaled(PxScale::from(size));
    let mut w = 0.0;
    let mut prev = None;
    for c in text.chars() {
        let id = sf.glyph_id(c);
        if let Some(p) = prev {
            w += sf.kern(p, id);
        }
        w += sf.h_advance(id);
        prev = Some(id);
    }
    w
}

/// Draw `text` with its baseline-box top-left at (x, y): y is the top of the ascent.
pub(super) fn draw_text(pm: &mut Pixmap, text: &str, x: f32, y: f32, size: f32, color: &Rgb) {
    let Some(f) = font() else { return };
    let sf = f.as_scaled(PxScale::from(size));
    let (w, h) = (pm.width() as i32, pm.height() as i32);
    let baseline = y + sf.ascent();
    let mut caret = x;
    let mut prev = None;
    let data = pm.data_mut();
    for c in text.chars() {
        let id = sf.glyph_id(c);
        if let Some(p) = prev {
            caret += sf.kern(p, id);
        }
        let glyph = id.with_scale_and_position(PxScale::from(size), point(caret, baseline));
        caret += sf.h_advance(id);
        prev = Some(id);
        let Some(outline) = f.outline_glyph(glyph) else { continue };
        let b = outline.px_bounds();
        outline.draw(|gx, gy, cov| {
            let (px, py) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
            if px < 0 || py < 0 || px >= w || py >= h || cov <= 0.0 {
                return;
            }
            // Source-over blend onto premultiplied RGBA.
            let i = ((py * w + px) * 4) as usize;
            let a = cov.min(1.0);
            let src = [color.0 as f32 * a, color.1 as f32 * a, color.2 as f32 * a, 255.0 * a];
            for k in 0..4 {
                data[i + k] = (src[k] + data[i + k] as f32 * (1.0 - a)).round().min(255.0) as u8;
            }
        });
    }
}

/// Size that makes `text` fit in `max_w`, starting from `size`.
pub(super) fn fit(text: &str, size: f32, max_w: f32) -> f32 {
    let w = text_width(text, size);
    if w > max_w && w > 0.0 { size * max_w / w } else { size }
}

/// Straight (not premultiplied) RGBA bytes, which is what tray icons take.
fn to_rgba(pm: &Pixmap) -> Vec<u8> {
    pm.pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

/// The tray icon as `size`×`size` straight RGBA (draw at 32 so it stays sharp at 200 % scaling).
pub fn tray_icon(state: IconState, size: u32) -> Vec<u8> {
    let mut pm = Pixmap::new(size, size).expect("icon size is non-zero");
    let s = size as f32;
    let (bg, label, weekly) = match state {
        IconState::Usage { session, weekly, level } => (level_color(level), number(session), weekly),
        IconState::Stale { session, weekly } => (GRAY, number(session), weekly),
        IconState::Loading => (GRAY, "…".to_string(), None),
        IconState::SignedOut => (GRAY, "?".to_string(), None),
    };
    rounded_rect(&mut pm, 0.0, 0.0, s, s, s * 0.22, &bg, 255);

    // Weekly bar along the bottom: a faint track and a white fill.
    let bar_h = (s * 0.16).round().max(2.0);
    let text_h = if weekly.is_some() { s - bar_h - s * 0.06 } else { s };
    if let Some(w) = weekly {
        let (x, y, bw) = (s * 0.14, s - bar_h - s * 0.08, s * 0.72);
        rect(&mut pm, x, y, bw, bar_h, &WHITE, 90);
        rect(&mut pm, x, y, bw * (w.clamp(0.0, 100.0) / 100.0), bar_h, &WHITE, 255);
    }

    let size_px = fit(&label, s * 0.72, s * 0.92);
    if let Some(f) = font() {
        let sf = f.as_scaled(PxScale::from(size_px));
        let cap = sf.ascent() * 0.72; // digits are about cap height
        let x = (s - text_width(&label, size_px)) / 2.0;
        let y = (text_h - cap) / 2.0 - (sf.ascent() - cap);
        draw_text(&mut pm, &label, x, y, size_px, &WHITE);
    }
    to_rgba(&pm)
}

/// `42.4` -> `"42"`; 100 and over stay three digits, the icon shrinks the text to fit.
fn number(percent: f32) -> String {
    format!("{}", percent.clamp(0.0, 999.0).round() as i64)
}

/// One row of the badge: a limit, its countdown and how it's going.
#[derive(Debug, Clone, PartialEq)]
pub struct BadgeRow {
    pub label: String,
    pub percent: f32,
    pub level: Level,
    /// Share of the window passed, 0..=1, when it has started.
    pub elapsed: Option<f32>,
    /// Right of the label: `"2h 14m left"`.
    pub left: String,
    /// Under the bar: `"Resets Mon 9:00 AM"` or a pace warning.
    pub sub: String,
    /// Color `sub` like the level: it's a warning.
    pub alert: bool,
}

const ROW_H: f64 = 48.0;

/// Space left and right of the compact badge's content, in logical pixels.
const COMPACT_PAD: f32 = 10.0;
/// Where the compact badge's text starts, after the clock icon.
const COMPACT_TEXT_X: f32 = 30.0;
const COMPACT_TEXT: f32 = 13.0;
const NOTE_TEXT: f32 = 12.0;

/// Badge size in logical pixels: a fixed width with a row per limit or, when compact,
/// one line exactly as wide as what it says.
pub fn badge_size(v: &BadgeView) -> (f64, f64) {
    if !v.compact {
        return (248.0, 10.0 + ROW_H * v.rows.len().max(1) as f64);
    }
    let text_end = match v.note.filter(|_| v.rows.is_empty()) {
        Some(note) => COMPACT_PAD + text_width(note, NOTE_TEXT),
        None => COMPACT_TEXT_X + text_width(v.compact_line, COMPACT_TEXT),
    };
    ((text_end + COMPACT_PAD).ceil() as f64, 30.0)
}

/// A usage bar: the track, the share of time passed in a lighter gray with a tick at
/// "now", and the usage as a thinner colored bar on top.
/// `bounds` is x, y, width, height.
pub(super) fn usage_bar(pm: &mut Pixmap, bounds: (f32, f32, f32, f32), percent: f32, elapsed: Option<f32>, color: &Rgb) {
    let (x, y, w, h) = bounds;
    rounded_rect(pm, x, y, w, h, h / 2.0, &TRACK, 255);
    if let Some(e) = elapsed {
        let ew = w * e.clamp(0.0, 1.0);
        rounded_rect(pm, x, y, ew.max(h), h, h / 2.0, &PASSED, 255);
    }
    let inset = (h * 0.3).round();
    let fill = w * (percent.clamp(0.0, 100.0) / 100.0);
    if fill > 0.0 {
        rounded_rect(pm, x, y + inset, fill.max(h - 2.0 * inset), h - 2.0 * inset, (h - 2.0 * inset) / 2.0, color, 255);
    }
    if let Some(e) = elapsed {
        let tick = (h * 0.2).max(1.5);
        rect(pm, x + (w * e.clamp(0.0, 1.0) - tick / 2.0).clamp(0.0, w - tick), y, tick, h, &NOW, 255);
    }
}

/// A small clock face, for the compact badge.
fn clock_icon(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, color: &Rgb) {
    let stroke = Stroke { width: (r * 0.24).max(1.2), line_cap: LineCap::Round, ..Stroke::default() };
    let mut pb = PathBuilder::new();
    pb.push_circle(cx, cy, r);
    pb.move_to(cx, cy - r * 0.55);
    pb.line_to(cx, cy);
    pb.line_to(cx + r * 0.4, cy + r * 0.28);
    if let Some(path) = pb.finish() {
        pm.stroke_path(&path, &paint(color, 255), &stroke, Transform::identity(), None);
    }
}

/// What the badge draws.
pub struct BadgeView<'a> {
    pub rows: &'a [BadgeRow],
    /// The compact badge's one line.
    pub compact_line: &'a str,
    pub compact: bool,
    pub stale: bool,
    /// Shown instead of numbers (signed out, loading).
    pub note: Option<&'a str>,
}

/// Draw the badge into 0x00RRGGBB pixels (softbuffer's format) at `scale`.
pub fn badge(width: u32, height: u32, scale: f32, v: &BadgeView) -> Vec<u32> {
    let mut pm = Pixmap::new(width.max(1), height.max(1)).expect("non-zero");
    let (w, h) = (width as f32, height as f32);
    pm.fill(Color::from_rgba8(SURFACE.0, SURFACE.1, SURFACE.2, 255));
    let u = |v: f32| v * scale;
    let accent = |level| if v.stale { STALE } else { level_accent(level) };

    if let Some(text) = v.note.filter(|_| v.rows.is_empty()) {
        let size = fit(text, u(NOTE_TEXT), w - u(COMPACT_PAD * 2.0 - 1.0));
        draw_text(&mut pm, text, u(COMPACT_PAD), (h - size * 1.2) / 2.0, size, &MUTED);
    } else if v.compact {
        let worst = v.rows.iter().map(|r| r.level).max().unwrap_or(Level::Ok);
        clock_icon(&mut pm, u(16.0), h / 2.0, u(6.5), &accent(worst));
        let size = fit(v.compact_line, u(COMPACT_TEXT), w - u(COMPACT_TEXT_X + COMPACT_PAD - 1.0));
        draw_text(&mut pm, v.compact_line, u(COMPACT_TEXT_X), (h - size * 1.25) / 2.0, size, &TEXT);
    } else {
        for (i, r) in v.rows.iter().enumerate() {
            let y = u(10.0 + ROW_H as f32 * i as f32);
            let color = accent(r.level);
            let size = u(12.5);
            draw_text(&mut pm, &r.label, u(12.0), y, size, &TEXT);
            let pct = percent_label(r.percent);
            draw_text(&mut pm, &pct, u(12.0) + text_width(&r.label, size) + u(6.0), y, size, &color);
            let left_size = fit(&r.left, size, w * 0.5);
            draw_text(&mut pm, &r.left, w - u(12.0) - text_width(&r.left, left_size), y, left_size, &TEXT);
            usage_bar(&mut pm, (u(12.0), y + u(19.0), w - u(24.0), u(9.0)), r.percent, r.elapsed, &color);
            // A pace warning is at least amber, however little is used so far.
            let alert = accent(r.level.max(Level::Warn));
            let sub_size = fit(&r.sub, u(11.0), w - u(24.0));
            draw_text(&mut pm, &r.sub, u(12.0), y + u(31.0), sub_size, if r.alert { &alert } else { &MUTED });
        }
    }
    to_xrgb(&pm)
}

/// softbuffer's 0x00RRGGBB pixels.
pub(super) fn to_xrgb(pm: &Pixmap) -> Vec<u32> {
    pm.pixels()
        .iter()
        .map(|p| {
            let c = p.demultiply();
            (c.red() as u32) << 16 | (c.green() as u32) << 8 | c.blue() as u32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_icon_has_the_right_size_and_is_opaque_in_the_middle() {
        for state in [
            IconState::Usage { session: 42.0, weekly: Some(18.0), level: Level::Ok },
            IconState::Stale { session: 100.0, weekly: None },
            IconState::Loading,
            IconState::SignedOut,
        ] {
            let px = tray_icon(state, 32);
            assert_eq!(px.len(), 32 * 32 * 4);
            assert_eq!(px[(16 * 32 + 16) * 4 + 3], 255);
        }
    }

    #[test]
    fn icon_background_follows_the_level() {
        let px = tray_icon(IconState::Usage { session: 90.0, weekly: None, level: Level::Critical }, 32);
        let c = level_color(Level::Critical);
        // A pixel near the corner but inside the rounding, away from the digits.
        let i = (8 * 32 + 2) * 4;
        assert_eq!((px[i], px[i + 1], px[i + 2]), (c.0, c.1, c.2));
    }

    #[test]
    fn badge_fills_the_buffer() {
        let rows = [BadgeRow {
            label: "Session".into(),
            percent: 42.0,
            level: Level::Ok,
            elapsed: Some(0.5),
            left: "2h 14m left".into(),
            sub: "Resets 4:30 PM".into(),
            alert: false,
        }];
        let (w, h) = (248, 58);
        let view = |compact, note| BadgeView { rows: &rows, compact_line: "2h 14m | 42%", compact, stale: false, note };
        assert_eq!(badge(w, h, 1.0, &view(false, None)).len(), (w * h) as usize);
        assert_eq!(badge(w, h, 1.0, &view(true, None)).len(), (w * h) as usize);
        let signed_out = BadgeView { rows: &[], compact_line: "", compact: false, stale: false, note: Some("Signed out") };
        assert_eq!(badge(w, h, 1.0, &signed_out).len(), (w * h) as usize);
    }

    #[test]
    fn compact_badge_is_as_wide_as_its_text() {
        let view = |line, note| BadgeView { rows: &[], compact_line: line, compact: true, stale: false, note };
        let padding = |v: &BadgeView, start: f32, text: &str, size: f32| badge_size(v).0 as f32 - start - text_width(text, size);
        for line in ["38m  |  8%", "2h 18m  |  8%  wk 53%", "Back at 12:14 PM  2h 14m"] {
            let right = padding(&view(line, None), COMPACT_TEXT_X, line, COMPACT_TEXT);
            assert!((COMPACT_PAD..COMPACT_PAD + 1.01).contains(&right), "{line}: {right}");
        }
        let right = padding(&view("", Some("Signed out")), COMPACT_PAD, "Signed out", NOTE_TEXT);
        assert!((COMPACT_PAD..COMPACT_PAD + 1.01).contains(&right));
    }

    #[test]
    fn usage_bar_shows_time_passed_behind_the_usage() {
        let mut pm = Pixmap::new(100, 10).unwrap();
        usage_bar(&mut pm, (0.0, 0.0, 100.0, 10.0), 20.0, Some(0.5), &level_accent(Level::Ok));
        let px = |x: u32, y: u32| {
            let c = pm.pixel(x, y).unwrap().demultiply();
            Rgb(c.red(), c.green(), c.blue())
        };
        assert_eq!(px(10, 5), level_accent(Level::Ok)); // usage, mid-height
        assert_eq!(px(35, 5), PASSED); // time passed, past the usage
        assert_eq!(px(50, 5), NOW); // the "now" tick
        assert_eq!(px(80, 5), TRACK); // time still to come
    }

    #[test]
    fn numbers() {
        assert_eq!(number(42.4), "42");
        assert_eq!(number(-1.0), "0");
        assert_eq!(number(100.0), "100");
    }
}

