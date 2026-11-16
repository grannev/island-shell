//! Voice input's state: a hold of the Copilot key from the press to the
//! result, and the pill it is drawn as. The island owns one `Voice`; the
//! app feeds it the key, the helper's events and the outcome.

use cairo::Context;

use crate::anim::Time;
use crate::island::{Font, Renderer, smoothstep};

/// A hold shorter than this is a tap: nothing is recognised.
pub const TAP: f64 = 0.3;
/// A hold stops by itself after this long.
pub const MAX_HOLD: f64 = 60.0;
/// The keyboard must reach the island this soon after the press, or the
/// release could never be seen.
pub const FOCUS_WAIT: f64 = 0.5;
/// How long a phrase may take to come back before the helper counts as
/// hung (it is killed and started afresh).
pub const RECOGNISE_WAIT: f64 = 20.0;
/// The same while the NPU compiles the model for the first time.
pub const FIRST_COMPILE_WAIT: f64 = 120.0;
const BARS: usize = 24;
/// How long a bar takes to rise to its level.
const BAR_EASE: f64 = 0.09;
/// From one bar to the next, px.
const BAR_PITCH: f64 = 6.0;
/// One walk through the glow's hues.
const GLOW_PERIOD: f64 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Idle,
    Listening,
    Recognising,
    Done,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// a command ran: its symbol (a `quick::glyph` name; None draws a
    /// tick), what was understood, how long to show it
    Ran { symbol: Option<&'static str>, text: String, hold: f64 },
    /// text went to the window
    Typed(String),
    /// waiting for «да» (or a click) before doing it
    Confirm(String),
    Failed(String),
    /// something to do first (voice input not set up): what, and how
    Help { title: String, detail: String },
    /// text was read off the screen and copied: what happened, how it begins
    Read { title: String, detail: String },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Release {
    /// too short, or the keyboard never came: cancel the capture
    Tap,
    /// recognise request `id`
    Stop(u64),
    /// nothing was being held
    Ignored,
    /// request `id` never came back: the helper is stuck
    Hung(u64),
}

pub struct Voice {
    id: u64,
    phase: Phase,
    /// when the hold began
    started: Time,
    /// when the phase began
    since: Time,
    focus: bool,
    /// the newest last: (level, when it arrived)
    bars: Vec<(f64, Time)>,
    caption: Option<String>,
    outcome: Option<Outcome>,
    /// the model is being compiled for the first time
    first_compile: bool,
    /// this request reads the screen rather than listens
    reading: bool,
    /// this hold is for the English model
    english: bool,
}

impl Default for Voice {
    fn default() -> Self {
        Voice { id: 0, phase: Phase::Idle, started: 0.0, since: 0.0, focus: false, bars: Vec::new(), caption: None, outcome: None, first_compile: false, reading: false, english: false }
    }
}

impl Voice {
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The current request.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The key went down: a new request, listening.
    pub fn start(&mut self, now: Time) -> u64 {
        self.id += 1;
        self.phase = Phase::Listening;
        self.started = now;
        self.since = now;
        self.focus = false;
        self.bars.clear();
        self.outcome = None;
        self.reading = false;
        self.english = false;
        self.id
    }

    /// This hold is for the English model (said in the pill's corner).
    pub fn english(&mut self, on: bool) {
        self.english = on;
    }

    /// A picture of the screen went to be read: a new request, waiting for
    /// its text (no key is held, so nothing here wants the keyboard).
    pub fn read(&mut self, now: Time) -> u64 {
        let id = self.start(now);
        self.phase = Phase::Recognising;
        self.reading = true;
        id
    }

    pub fn reading(&self) -> bool {
        self.reading
    }

    /// The island has the keyboard: the release can be seen now.
    pub fn focus_seen(&mut self) {
        if self.phase == Phase::Listening {
            self.focus = true;
        }
    }

    /// The key came up.
    pub fn released(&mut self, now: Time) -> Release {
        if self.phase != Phase::Listening {
            return Release::Ignored;
        }
        if now - self.started < TAP {
            self.phase = Phase::Idle;
            return Release::Tap;
        }
        self.phase = Phase::Recognising;
        self.since = now;
        Release::Stop(self.id)
    }

    /// The island had the keyboard before the press (the launcher): no
    /// enter will come. `keys_held`: Super and Shift are still down; if
    /// not, the key came up before the command arrived.
    pub fn focused_already(&mut self, keys_held: bool, now: Time) -> Release {
        self.focus_seen();
        if keys_held { Release::Ignored } else { self.released(now) }
    }

    /// Typing request `id` failed: shown unless a newer hold has begun.
    pub fn type_failed(&mut self, id: u64, reason: &str, now: Time) -> bool {
        if id != self.id || matches!(self.phase, Phase::Listening | Phase::Recognising) {
            return false;
        }
        self.finish(Outcome::Failed(reason.to_string()), now);
        true
    }

    fn recognise_wait(&self) -> f64 {
        if self.first_compile { FIRST_COMPILE_WAIT } else { RECOGNISE_WAIT }
    }

    /// Time running out: no keyboard after `FOCUS_WAIT` (the release would
    /// never be seen), `MAX_HOLD` reached, or no answer after the release.
    pub fn check(&mut self, now: Time) -> Option<Release> {
        if self.phase == Phase::Recognising && now - self.since >= self.recognise_wait() {
            self.finish(Outcome::Failed("Распознавание не ответило".into()), now);
            return Some(Release::Hung(self.id));
        }
        if self.phase != Phase::Listening {
            return None;
        }
        if !self.focus && now - self.started >= FOCUS_WAIT {
            self.finish(Outcome::Failed("Нет фокуса клавиатуры".into()), now);
            return Some(Release::Tap);
        }
        if now - self.started >= MAX_HOLD {
            self.phase = Phase::Recognising;
            self.since = now;
            return Some(Release::Stop(self.id));
        }
        None
    }

    pub fn holding(&self) -> bool {
        self.phase == Phase::Listening && self.focus
    }

    /// A loudness from the helper, 0..1: a new bar on the right.
    pub fn level(&mut self, id: u64, rms: f64, now: Time) {
        if id != self.id || self.phase != Phase::Listening {
            return;
        }
        self.bars.push((rms.clamp(0.0, 1.0), now));
        if self.bars.len() > BARS {
            self.bars.remove(0);
        }
    }

    /// Bar `i` (0 the oldest, `BARS - 1` the newest) as drawn now.
    pub fn bar(&self, i: usize, now: Time) -> f64 {
        let missing = BARS - self.bars.len();
        if i < missing {
            return 0.0;
        }
        let (level, at) = self.bars[i - missing];
        level * smoothstep((now - at) / BAR_EASE)
    }

    /// What the helper says about the model.
    pub fn state(&mut self, loading: bool, first: bool, cpu: bool) {
        self.first_compile = loading && first;
        self.caption = match (loading, first, cpu) {
            (true, true, _) => Some("первая загрузка".into()),
            (true, false, _) => Some("загрузка…".into()),
            (false, _, true) => Some("CPU".into()),
            _ => None,
        };
    }

    /// The pill's corner: what the model is doing, else the language
    /// when it is not the usual one.
    pub fn caption(&self) -> Option<&str> {
        self.caption.as_deref().or(self.english.then_some("EN"))
    }

    /// Text came for request `id`; false when it is not the one awaited.
    pub fn recognised(&mut self, id: u64, _now: Time) -> bool {
        id == self.id && self.phase == Phase::Recognising
    }

    pub fn finish(&mut self, outcome: Outcome, now: Time) {
        self.phase = if matches!(outcome, Outcome::Failed(_) | Outcome::Help { .. }) { Phase::Failed } else { Phase::Done };
        self.since = now;
        self.outcome = Some(outcome);
    }

    #[cfg(test)]
    pub fn outcome(&self) -> Option<&Outcome> {
        self.outcome.as_ref()
    }

    pub fn cancel(&mut self, _now: Time) {
        self.phase = Phase::Idle;
        self.outcome = None;
    }

    pub fn wants_keyboard(&self) -> bool {
        self.phase == Phase::Listening
    }

    /// The pill is up.
    pub fn active(&self) -> bool {
        self.phase != Phase::Idle
    }

    /// Waiting for «да».
    pub fn confirming(&self) -> bool {
        self.phase == Phase::Done && matches!(self.outcome, Some(Outcome::Confirm(_)))
    }

    pub fn size(&self) -> (f64, f64) {
        match (&self.phase, &self.outcome) {
            (Phase::Done, Some(Outcome::Confirm(_) | Outcome::Read { .. })) | (_, Some(Outcome::Help { .. })) => (420.0, 92.0),
            (Phase::Done | Phase::Failed, _) => (380.0, 56.0),
            _ => (300.0, 56.0),
        }
    }

    fn hold(&self) -> f64 {
        match &self.outcome {
            Some(Outcome::Ran { hold, .. }) => *hold,
            Some(Outcome::Typed(_)) => 0.6,
            Some(Outcome::Confirm(_)) => 5.0,
            Some(Outcome::Failed(_)) => 1.4,
            Some(Outcome::Help { .. }) => 4.0,
            Some(Outcome::Read { .. }) => 2.6,
            None => 0.0,
        }
    }

    /// When something is due: a timeout while listening, the fold after a
    /// result.
    pub fn deadline(&self) -> Option<Time> {
        match self.phase {
            Phase::Listening if !self.focus => Some(self.started + FOCUS_WAIT),
            Phase::Listening => Some(self.started + MAX_HOLD),
            Phase::Recognising => Some(self.since + self.recognise_wait()),
            Phase::Done | Phase::Failed => Some(self.since + self.hold()),
            _ => None,
        }
    }

    /// The result has been shown long enough.
    pub fn over(&self, now: Time) -> bool {
        matches!(self.phase, Phase::Done | Phase::Failed) && now >= self.since + self.hold() - 1e-9
    }

    /// The frame's light while it listens: a slow walk through Apple
    /// Intelligence's hues.
    pub fn glow(&self, now: Time) -> Option<(f64, f64, f64)> {
        if !matches!(self.phase, Phase::Listening | Phase::Recognising) {
            return None;
        }
        const HUES: [(f64, f64, f64); 4] = [(0.25, 0.55, 1.0), (0.69, 0.32, 0.87), (1.0, 0.35, 0.60), (1.0, 0.62, 0.20)];
        let t = (now - self.started).max(0.0) / GLOW_PERIOD * HUES.len() as f64;
        let (i, k) = (t.floor() as usize % HUES.len(), smoothstep(t.fract()));
        let (a, b) = (HUES[i], HUES[(i + 1) % HUES.len()]);
        Some((a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k, a.2 + (b.2 - a.2) * k))
    }

    /// The pill's content in the box at (`x0`, `y0`), `w`×`h`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&self, cr: &Context, renderer: &Renderer, x0: f64, y0: f64, w: f64, h: f64, alpha: f64, now: Time) {
        if alpha <= 0.0 || self.phase == Phase::Idle {
            return;
        }
        let cy = y0 + 28.0;
        let (sx, tx) = (x0 + 30.0, x0 + 56.0);
        let orange = crate::menu_style::ORANGE;
        match (&self.phase, &self.outcome) {
            (Phase::Listening | Phase::Recognising, _) => {
                if self.reading {
                    crate::menu_style::well(cr, sx, cy, 16.0, Some(crate::menu_style::TEAL), alpha * 0.22);
                    viewfinder(cr, sx, cy, 1.0, (1.0, 1.0, 1.0), alpha);
                } else {
                    crate::menu_style::well(cr, sx, cy, 16.0, Some(orange), alpha * 0.22);
                    crate::quick::mic(cr, sx, cy, false, alpha);
                }
                // the bars sit in the middle of what the caption leaves
                let mut right = x0 + w - 16.0;
                if let Some(caption) = self.caption() {
                    let layout = renderer.layout(cr, caption, Font::Tiny);
                    let (_, ext) = layout.pixel_extents();
                    right -= ext.width() as f64;
                    cr.set_source_rgba(1.0, 1.0, 1.0, 0.6 * alpha);
                    cr.move_to(right.round(), (cy - ext.height() as f64 / 2.0).round());
                    pangocairo::functions::show_layout(cr, &layout);
                    right -= 10.0;
                }
                let span = BARS as f64 * BAR_PITCH;
                self.draw_bars(cr, (tx + ((right - tx) - span).max(0.0) / 2.0).round(), cy, alpha, now);
            }
            (Phase::Done, Some(Outcome::Ran { symbol, text, .. })) => {
                let green = crate::edge::SUCCESS_GREEN;
                crate::menu_style::well(cr, sx, cy, 16.0, Some(green), alpha * 0.22);
                match symbol {
                    Some(name) => crate::quick::glyph(cr, name, sx, cy, 1.0, (1.0, 1.0, 1.0, alpha)),
                    None => tick(cr, sx, cy, green, alpha),
                }
                line(cr, renderer, text, tx, cy, x0 + w - 18.0 - tx, (1.0, 1.0, 1.0), alpha, 0.0);
            }
            (Phase::Done, Some(Outcome::Typed(text))) => {
                // the text drops out of the pill's lower edge as it folds
                let k = smoothstep((now - (self.since + self.hold() - 0.3)) / 0.3);
                crate::menu_style::well(cr, sx, cy, 16.0, Some(crate::menu_style::TEAL), alpha * 0.22);
                crate::quick::glyph(cr, "keyboard", sx, cy, 1.0, (1.0, 1.0, 1.0, alpha));
                line(cr, renderer, text, tx, cy, x0 + w - 18.0 - tx, (1.0, 1.0, 1.0), alpha * (1.0 - k), 12.0 * k);
            }
            (Phase::Done, Some(Outcome::Confirm(text))) => {
                let red = crate::menu_style::RED;
                let cy = y0 + h / 2.0;
                crate::menu_style::well(cr, sx + 6.0, cy, 21.0, Some(red), alpha * 0.22);
                crate::quick::glyph(cr, "logout", sx + 6.0, cy, 1.0, (red.0, red.1, red.2, alpha));
                let title = renderer.layout_ellipsized(cr, text, Font::Caption, w - 100.0, 1);
                cr.set_source_rgba(red.0, red.1, red.2, alpha);
                cr.move_to(x0 + 70.0, cy - 23.0);
                pangocairo::functions::show_layout(cr, &title);
                let detail = renderer.layout_ellipsized(cr, "Скажите «да» или нажмите", Font::Small, w - 100.0, 1);
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.72 * alpha);
                cr.move_to(x0 + 70.0, cy + 3.0);
                pangocairo::functions::show_layout(cr, &detail);
            }
            (Phase::Done, Some(Outcome::Read { title, detail })) => {
                let green = crate::edge::SUCCESS_GREEN;
                let cy = y0 + h / 2.0;
                crate::menu_style::well(cr, sx + 6.0, cy, 21.0, Some(green), alpha * 0.22);
                viewfinder(cr, sx + 6.0, cy, 1.25, green, alpha);
                let first = renderer.layout_ellipsized(cr, title, Font::Caption, w - 100.0, 1);
                cr.set_source_rgba(1.0, 1.0, 1.0, alpha);
                cr.move_to(x0 + 70.0, cy - 23.0);
                pangocairo::functions::show_layout(cr, &first);
                let second = renderer.layout_ellipsized(cr, detail, Font::Small, w - 100.0, 1);
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.72 * alpha);
                cr.move_to(x0 + 70.0, cy + 3.0);
                pangocairo::functions::show_layout(cr, &second);
            }
            (Phase::Failed, Some(Outcome::Help { title, detail })) => {
                let orange = crate::menu_style::ORANGE;
                let cy = y0 + h / 2.0;
                crate::menu_style::well(cr, sx + 6.0, cy, 21.0, Some(orange), alpha * 0.22);
                if self.reading {
                    viewfinder(cr, sx + 6.0, cy, 1.25, orange, alpha);
                } else {
                    crate::quick::mic(cr, sx + 6.0, cy, true, alpha);
                }
                let first = renderer.layout_ellipsized(cr, title, Font::Caption, w - 100.0, 1);
                cr.set_source_rgba(orange.0, orange.1, orange.2, alpha);
                cr.move_to(x0 + 70.0, cy - 23.0);
                pangocairo::functions::show_layout(cr, &first);
                let second = renderer.layout_ellipsized(cr, detail, Font::Small, w - 100.0, 1);
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.72 * alpha);
                cr.move_to(x0 + 70.0, cy + 3.0);
                pangocairo::functions::show_layout(cr, &second);
            }
            (Phase::Failed, outcome) => {
                let red = crate::menu_style::RED;
                let text = match outcome { Some(Outcome::Failed(t)) => t.as_str(), _ => "Не расслышал" };
                // a shake, as a refused password does
                let t = (now - self.since) / 0.4;
                let dx = if t < 1.0 { 6.0 * (t * 6.0 * std::f64::consts::PI).sin() * (1.0 - t) } else { 0.0 };
                crate::menu_style::well(cr, sx + dx, cy, 16.0, Some(red), alpha * 0.22);
                if self.reading {
                    viewfinder(cr, sx + dx, cy, 1.0, red, alpha);
                } else {
                    crate::quick::mic(cr, sx + dx, cy, true, alpha);
                }
                line(cr, renderer, text, tx + dx, cy, x0 + w - 18.0 - tx, red, alpha, 0.0);
            }
            _ => {}
        }
    }

    fn draw_bars(&self, cr: &Context, x: f64, cy: f64, alpha: f64, now: Time) {
        let (r, g, b) = (0.4, 0.851, 1.0); // #66D9FF, the equaliser's cyan
        cr.save().unwrap();
        cr.set_line_cap(cairo::LineCap::Round);
        cr.set_line_width(3.0);
        for i in 0..BARS {
            let level = match self.phase {
                Phase::Listening => self.bar(i, now),
                // recognising: a shimmer runs along low bars
                _ => {
                    let wave = ((now - self.since) * 7.0 - i as f64 * 0.45).cos().max(0.0);
                    0.08 + 0.22 * wave * wave
                }
            };
            let half = 2.0 + 13.0 * level;
            let bx = x + 1.5 + i as f64 * BAR_PITCH;
            cr.set_source_rgba(r, g, b, alpha * (0.55 + 0.45 * level));
            cr.move_to(bx, cy - half);
            cr.line_to(bx, cy + half);
            let _ = cr.stroke();
        }
        cr.restore().unwrap();
    }
}

/// One line of text centred on `cy`, `dy` lower.
#[allow(clippy::too_many_arguments)]
fn line(cr: &Context, renderer: &Renderer, text: &str, x: f64, cy: f64, width: f64, rgb: (f64, f64, f64), alpha: f64, dy: f64) {
    if alpha <= 0.0 {
        return;
    }
    let layout = renderer.layout_ellipsized(cr, text, Font::Caption, width, 1);
    let (_, ext) = layout.pixel_extents();
    cr.set_source_rgba(rgb.0, rgb.1, rgb.2, alpha);
    cr.move_to(x.round(), (cy - ext.height() as f64 / 2.0 + dy).round());
    pangocairo::functions::show_layout(cr, &layout);
}

/// Lines of text in a viewfinder's corners (after SF Symbols'
/// text.viewfinder), `k` times its 16 px.
fn viewfinder(cr: &Context, cx: f64, cy: f64, k: f64, rgb: (f64, f64, f64), alpha: f64) {
    cr.save().unwrap();
    cr.new_path();
    cr.translate(cx, cy);
    cr.scale(k, k);
    cr.set_line_width(1.7);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    let (edge, arm, r) = (8.0, 3.2, 2.2);
    for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        cr.move_to(sx * edge, sy * (edge - arm));
        cr.line_to(sx * edge, sy * (edge - r));
        cr.curve_to(sx * edge, sy * (edge - r * 0.45), sx * (edge - r * 0.45), sy * edge, sx * (edge - r), sy * edge);
        cr.line_to(sx * (edge - arm), sy * edge);
    }
    for (y, right) in [(-3.2, 4.2), (0.0, 4.2), (3.2, 0.8)] {
        cr.move_to(-4.2, y);
        cr.line_to(right, y);
    }
    cr.set_source_rgba(rgb.0, rgb.1, rgb.2, alpha);
    let _ = cr.stroke();
    cr.restore().unwrap();
}

fn tick(cr: &Context, cx: f64, cy: f64, rgb: (f64, f64, f64), alpha: f64) {
    cr.save().unwrap();
    cr.new_path();
    cr.set_line_width(2.4);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    cr.move_to(cx - 6.0, cy + 0.5);
    cr.line_to(cx - 1.5, cy + 5.0);
    cr.line_to(cx + 6.5, cy - 5.0);
    cr.set_source_rgba(rgb.0, rgb.1, rgb.2, alpha);
    let _ = cr.stroke();
    cr.restore().unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognising_times_out_and_asks_for_a_new_helper() {
        let mut v = Voice::default();
        let id = held(&mut v, 0.0);
        v.released(1.0);
        assert_eq!(v.deadline(), Some(1.0 + RECOGNISE_WAIT));
        assert_eq!(v.check(1.0 + RECOGNISE_WAIT - 0.1), None);
        assert_eq!(v.check(1.0 + RECOGNISE_WAIT + 0.1), Some(Release::Hung(id)));
        assert_eq!(v.phase(), Phase::Failed);
    }

    #[test]
    fn a_first_compile_gets_longer_to_answer() {
        let mut v = Voice::default();
        held(&mut v, 0.0);
        v.state(true, true, false);
        v.released(1.0);
        assert_eq!(v.check(1.0 + RECOGNISE_WAIT + 1.0), None);
        assert_eq!(v.deadline(), Some(1.0 + FIRST_COMPILE_WAIT));
    }

    #[test]
    fn a_tap_already_over_when_the_island_had_the_keyboard_is_a_tap() {
        let mut v = Voice::default();
        v.start(0.0);
        assert_eq!(v.focused_already(false, 0.05), Release::Tap);
        assert_eq!(v.phase(), Phase::Idle);
        let mut v = Voice::default();
        v.start(0.0);
        assert_eq!(v.focused_already(true, 0.05), Release::Ignored);
        assert!(v.holding());
    }

    #[test]
    fn a_late_typing_failure_does_not_touch_a_newer_hold() {
        let mut v = Voice::default();
        let first = held(&mut v, 0.0);
        v.released(1.0);
        v.recognised(first, 1.2);
        v.finish(Outcome::Typed("привет".into()), 1.2);
        let second = held(&mut v, 1.5);
        assert!(!v.type_failed(first, "wtype", 1.9));
        assert_eq!(v.phase(), Phase::Listening);
        assert_eq!(v.released(2.5), Release::Stop(second));
        // with no newer hold, the failure is shown
        let mut v = Voice::default();
        let id = held(&mut v, 0.0);
        v.released(1.0);
        v.recognised(id, 1.2);
        v.finish(Outcome::Typed("привет".into()), 1.2);
        assert!(v.type_failed(id, "Текст в буфере обмена", 2.0));
        assert_eq!(v.phase(), Phase::Failed);
    }

    #[test]
    fn reading_the_screen_waits_without_the_keyboard() {
        let mut v = Voice::default();
        let id = v.read(2.0);
        assert_eq!(v.phase(), Phase::Recognising);
        assert!(v.active() && v.reading() && !v.wants_keyboard() && !v.holding());
        assert!(v.glow(2.5).is_some());
        assert_eq!(v.size(), (300.0, 56.0));
        // the key's release means nothing to it
        assert_eq!(v.released(2.1), Release::Ignored);
        assert!(v.recognised(id, 2.6));
        v.finish(Outcome::Read { title: "Текст скопирован · 2 строки".into(), detail: "Привет, мир".into() }, 2.6);
        assert_eq!(v.phase(), Phase::Done);
        assert_eq!(v.size(), (420.0, 92.0));
        assert!(!v.over(2.6 + 2.5));
        assert!(v.over(2.6 + 2.7));
        // a hold after it is speech again
        v.start(6.0);
        assert!(!v.reading());
    }

    #[test]
    fn an_english_hold_says_so() {
        let mut v = Voice::default();
        v.start(0.0);
        assert_eq!(v.caption(), None);
        v.english(true);
        assert_eq!(v.caption(), Some("EN"));
        // what the model is doing comes first
        v.state(true, false, false);
        assert_eq!(v.caption(), Some("загрузка…"));
        v.state(false, false, false);
        assert_eq!(v.caption(), Some("EN"));
        // the next hold is the usual one again
        v.start(5.0);
        assert_eq!(v.caption(), None);
    }

    #[test]
    fn reading_that_never_answers_is_hung() {
        let mut v = Voice::default();
        let id = v.read(0.0);
        assert_eq!(v.check(RECOGNISE_WAIT + 0.1), Some(Release::Hung(id)));
    }

    #[test]
    fn setup_help_is_two_lines_held_longer() {
        let mut v = Voice::default();
        v.start(0.0);
        v.finish(Outcome::Help { title: "Голос не установлен".into(), detail: "sh scripts/voice-setup.sh".into() }, 0.1);
        assert_eq!(v.size(), (420.0, 92.0));
        assert!(!v.over(4.0));
        assert!(v.over(4.2));
        assert!(!v.wants_keyboard());
    }

    fn held(v: &mut Voice, at: Time) -> u64 {
        let id = v.start(at);
        v.focus_seen();
        id
    }

    #[test]
    fn tap_before_focus_cancels() {
        let mut v = Voice::default();
        v.start(0.0);
        assert_eq!(v.released(0.1), Release::Tap);
        assert_eq!(v.phase(), Phase::Idle);
        assert!(!v.active());
    }

    #[test]
    fn hold_then_release_stops() {
        let mut v = Voice::default();
        let id = held(&mut v, 0.0);
        assert!(v.holding());
        assert!(v.wants_keyboard());
        assert_eq!(v.released(1.2), Release::Stop(id));
        assert_eq!(v.phase(), Phase::Recognising);
        assert!(!v.wants_keyboard());
        assert_eq!(v.released(1.3), Release::Ignored);
    }

    #[test]
    fn stale_result_is_ignored() {
        let mut v = Voice::default();
        let first = held(&mut v, 0.0);
        v.released(1.0);
        let second = held(&mut v, 1.5);
        assert_ne!(first, second);
        assert!(!v.recognised(first, 1.6));
        assert_eq!(v.phase(), Phase::Listening);
        assert_eq!(v.released(2.5), Release::Stop(second));
        assert!(v.recognised(second, 2.7));
    }

    #[test]
    fn max_hold_stops_by_itself() {
        let mut v = Voice::default();
        let id = held(&mut v, 0.0);
        assert_eq!(v.deadline(), Some(MAX_HOLD));
        assert_eq!(v.check(59.9), None);
        assert_eq!(v.check(60.0), Some(Release::Stop(id)));
        assert_eq!(v.phase(), Phase::Recognising);
    }

    #[test]
    fn no_keyboard_focus_fails_the_hold() {
        let mut v = Voice::default();
        v.start(0.0);
        assert_eq!(v.deadline(), Some(FOCUS_WAIT));
        assert_eq!(v.check(0.4), None);
        assert_eq!(v.check(0.6), Some(Release::Tap));
        assert_eq!(v.phase(), Phase::Failed);
    }

    #[test]
    fn done_folds_after_deadline() {
        let mut v = Voice::default();
        let id = held(&mut v, 0.0);
        v.released(1.0);
        assert!(v.recognised(id, 1.2));
        v.finish(Outcome::Ran { symbol: None, text: "Таймер".into(), hold: 0.8 }, 5.0);
        assert_eq!(v.phase(), Phase::Done);
        assert!(!v.over(5.79));
        assert!(v.over(5.81));
        assert_eq!(v.deadline(), Some(5.8));
    }

    #[test]
    fn failed_holds_longer() {
        let mut v = Voice::default();
        held(&mut v, 0.0);
        v.released(1.0);
        v.finish(Outcome::Failed("Не расслышал".into()), 2.0);
        assert_eq!(v.phase(), Phase::Failed);
        assert!(!v.over(3.3));
        assert!(v.over(3.41));
    }

    #[test]
    fn levels_ease() {
        let mut v = Voice::default();
        let id = held(&mut v, 0.0);
        v.level(id, 1.0, 1.0);
        let newest = BARS - 1;
        assert!(v.bar(newest, 1.01) < 0.5);
        assert!(v.bar(newest, 1.12) > 0.99);
        // a stale request's levels do not move the bars
        v.level(id + 7, 0.0, 1.2);
        assert!(v.bar(newest, 1.3) > 0.99);
    }

    #[test]
    fn glow_only_while_active() {
        let mut v = Voice::default();
        assert_eq!(v.glow(0.0), None);
        let id = held(&mut v, 0.0);
        assert!(v.glow(0.5).is_some());
        v.released(1.0);
        assert!(v.glow(1.1).is_some());
        v.recognised(id, 1.2);
        v.finish(Outcome::Typed("привет".into()), 1.2);
        assert_eq!(v.glow(1.3), None);
    }

    #[test]
    fn captions_say_what_the_model_is_doing() {
        let mut v = Voice::default();
        held(&mut v, 0.0);
        v.state(true, true, false);
        assert_eq!(v.caption(), Some("первая загрузка"));
        v.state(true, false, false);
        assert_eq!(v.caption(), Some("загрузка…"));
        v.state(false, false, true);
        assert_eq!(v.caption(), Some("CPU"));
        v.state(false, false, false);
        assert_eq!(v.caption(), None);
    }

    #[test]
    fn sizes() {
        let mut v = Voice::default();
        let id = held(&mut v, 0.0);
        assert_eq!(v.size(), (300.0, 56.0));
        v.released(1.0);
        v.recognised(id, 1.1);
        v.finish(Outcome::Confirm("Выйти из сеанса?".into()), 1.1);
        assert_eq!(v.size(), (420.0, 92.0));
    }
}
