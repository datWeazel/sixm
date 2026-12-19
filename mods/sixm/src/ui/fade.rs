//! `screen.fade(to, ms)`: a black cover over the game's picture, painted by
//! egui. It is not the game's own fade, which pauses a good many of sixm's
//! systems: other players keep moving behind it.
//!
//! Each resource has at most one fade. The screen shows the darkest of them.
//! A fade is dropped when its resource stops, fails to start or the player
//! leaves the server (see `resources.rs`), and a black screen a script holds
//! lets go by itself after [`HOLD`] seconds, so no script can leave the
//! player looking at nothing.

use std::collections::BTreeMap;

use sixm_egui::egui;

/// The longest a fade takes, in milliseconds.
pub const MAX_MS: f64 = 10_000.0;
/// Safety bound: a resource cannot keep its cover up by repeating or
/// retargeting non-zero requests. After a lift it must ask for clear.
pub const HOLD: f64 = 60.0;
/// How long that lift takes.
const LIFT: f64 = 1.0;

/// One resource's fade: from one strength to another, starting at `start`
/// (seconds, the game's clock).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fade {
    from: f32,
    to: f32,
    start: f64,
    secs: f64,
    lift_at: f64,
    /// The start of the resource this was asked in (see `Shared::start_epoch`).
    pub epoch: u64,
}

impl Fade {
    /// How dark the screen is from this fade at `now`: 0 clear to 1 black.
    /// Straight from `from` to `to` over the time asked for, then held, then
    /// (above 0 only) lifted once the hold is over.
    pub fn alpha(&self, now: f64) -> f32 {
        let t = (now.min(self.lift_at) - self.start).max(0.0);
        let at = if t < self.secs {
            self.from + (self.to - self.from) * (t / self.secs) as f32
        } else {
            self.to
        };
        at * (1.0 - ((now - self.lift_at) / LIFT).clamp(0.0, 1.0) as f32)
    }

    /// Whether this fade has nothing left to show: it ended clear, or it
    /// lifted after its hold.
    pub fn over(&self, now: f64) -> bool {
        (self.to == 0.0 && now - self.start >= self.secs) || now >= self.lift_at + LIFT
    }
}

/// Every resource's fade.
#[derive(Default, Debug)]
pub struct Fades(BTreeMap<String, Fade>);

impl Fades {
    /// `owner` asks for the screen at strength `to` over `ms` milliseconds,
    /// from where its fade is now. Asking for what it already asked for
    /// changes nothing (a script may do so every frame), and nothing is kept
    /// for a request that has no effect. `to` is 0 to 1 and `ms` 0 to
    /// [`MAX_MS`]; the caller has checked them.
    pub fn ask(&mut self, owner: &str, to: f32, ms: f64, now: f64, epoch: u64) {
        let previous = self.0.get(owner).copied();
        // Keep one expired entry until clear: dropping it here or while
        // drawing would make a repeated request start a new blackout.
        if to > 0.0 && previous.is_some_and(|f| now >= f.lift_at && (f.to > 0.0 || !f.over(now))) {
            return;
        }
        let seen = previous.filter(|f| !f.over(now));
        if seen.is_some_and(|f| f.to == to) {
            return;
        }
        let from = seen.map_or(0.0, |f| f.alpha(now));
        if from == to {
            self.0.remove(owner);
            return;
        }
        let fade = Fade {
            from,
            to,
            start: now,
            secs: ms / 1000.0,
            lift_at: seen.map_or(now + ms / 1000.0 + HOLD, |f| f.lift_at),
            epoch,
        };
        self.0.insert(owner.to_owned(), fade);
    }

    /// `owner`'s fade goes: the screen is clear of it at once.
    pub fn release(&mut self, owner: &str) {
        self.0.remove(owner);
    }

    /// `owner`'s fade goes, if it was asked in the start `epoch`: a start
    /// handler that failed takes back what it did.
    pub fn roll_back(&mut self, owner: &str, epoch: u64) {
        if self.0.get(owner).is_some_and(|f| f.epoch == epoch) {
            self.0.remove(owner);
        }
    }

    /// Every fade gone (the player left the server, sixm unloads).
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// How dark the screen is now: the darkest of the fades. An expired
    /// non-zero request keeps one entry until its owner asks for clear.
    pub fn alpha(&mut self, now: f64) -> f32 {
        self.0.retain(|_, f| f.to != 0.0 || !f.over(now));
        self.0.values().map(|f| f.alpha(now)).fold(0.0, f32::max)
    }

    /// `owner`'s own cover at `now`, as `screen.faded` gives it: how dark it
    /// is (0 to 1) and where it is going (`to`, or 0 once the hold is over
    /// and it lifts). `(0, 0)` with no cover.
    pub fn state(&self, owner: &str, now: f64) -> (f32, f32) {
        match self.0.get(owner) {
            Some(f) if !f.over(now) => (f.alpha(now), if now >= f.lift_at { 0.0 } else { f.to }),
            _ => (0.0, 0.0),
        }
    }

    pub fn has(&self, owner: &str) -> bool {
        self.0.contains_key(owner)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Covers `screen` in black at strength `alpha`, under whatever is painted
/// after it into `ui`.
pub fn paint(ui: &egui::Ui, screen: egui::Rect, alpha: f32) {
    let alpha = if alpha.is_finite() {
        alpha.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if alpha > 0.0 {
        let shade = egui::Color32::from_black_alpha((alpha * 255.0).round() as u8);
        ui.painter().rect_filled(screen, 0.0, shade);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(got: f32, want: f32) {
        assert!((got - want).abs() < 1e-4, "{got}, not {want}");
    }

    #[test]
    fn a_fade_goes_straight_from_clear_to_black_and_stays() {
        let mut f = Fades::default();
        f.ask("a", 1.0, 1000.0, 10.0, 1);
        near(f.alpha(10.0), 0.0);
        near(f.alpha(10.25), 0.25);
        near(f.alpha(10.5), 0.5);
        near(f.alpha(11.0), 1.0);
        near(f.alpha(40.0), 1.0);
    }

    #[test]
    fn no_time_is_at_once_and_a_clock_going_back_is_the_start() {
        let mut f = Fades::default();
        f.ask("a", 1.0, 0.0, 10.0, 1);
        near(f.alpha(10.0), 1.0);
        let mut g = Fades::default();
        g.ask("a", 1.0, 1000.0, 10.0, 1);
        near(g.alpha(5.0), 0.0);
    }

    #[test]
    fn a_new_target_starts_from_where_the_screen_is() {
        let mut f = Fades::default();
        f.ask("a", 1.0, 1000.0, 0.0, 1);
        f.ask("a", 0.0, 1000.0, 0.5, 1);
        near(f.alpha(0.5), 0.5);
        near(f.alpha(1.0), 0.25);
        near(f.alpha(1.5), 0.0);
        assert!(f.is_empty(), "a fade that ended clear is dropped");
    }

    #[test]
    fn asking_for_the_same_every_frame_keeps_one_fade_and_its_time() {
        let mut f = Fades::default();
        for frame in 0..3000 {
            f.ask("a", 1.0, 1000.0, f64::from(frame) / 60.0, 1);
        }
        assert_eq!(f.0.len(), 1);
        // The first request's clock ran on: black well before the last frame.
        assert_eq!(f.0["a"].start, 0.0);
        near(f.alpha(1.0), 1.0);
        // Clear asked for every frame while clear keeps nothing at all.
        let mut g = Fades::default();
        for frame in 0..1000 {
            g.ask("a", 0.0, 500.0, f64::from(frame), 1);
        }
        assert!(g.is_empty());
    }

    #[test]
    fn the_screen_shows_the_darkest_and_one_resource_cannot_clear_anothers() {
        let mut f = Fades::default();
        f.ask("a", 0.4, 0.0, 0.0, 1);
        f.ask("b", 0.8, 0.0, 0.0, 1);
        near(f.alpha(1.0), 0.8);
        f.ask("b", 0.0, 0.0, 1.0, 1);
        near(f.alpha(1.0), 0.4);
        f.release("a");
        near(f.alpha(1.0), 0.0);
    }

    #[test]
    fn a_black_screen_a_script_forgot_lifts_by_itself() {
        let mut f = Fades::default();
        f.ask("a", 1.0, 1000.0, 0.0, 1);
        near(f.alpha(1.0 + HOLD - 0.01), 1.0);
        near(f.alpha(1.0 + HOLD + 0.5), 0.5);
        let after = 1.0 + HOLD + LIFT;
        near(f.alpha(after), 0.0);
        f.ask("a", 1.0, 0.0, after, 1);
        near(f.alpha(after), 0.0);
        f.ask("a", 0.0, 1000.0, after, 1);
        assert!(f.is_empty());
        f.ask("a", 1.0, 0.0, after, 1);
        near(f.alpha(after), 1.0);
    }

    #[test]
    fn changing_the_target_cannot_delay_the_lift() {
        let mut f = Fades::default();
        f.ask("a", 1.0, 0.0, 0.0, 1);
        for tick in 1..300 {
            f.ask("a", if tick % 2 == 0 { 1.0 } else { 0.8 }, 0.0, f64::from(tick), 1);
        }
        near(f.alpha(300.0), 0.0);
        assert_eq!(f.0.len(), 1);
    }

    #[test]
    fn what_a_resource_held_goes_with_it() {
        let mut f = Fades::default();
        f.ask("a", 1.0, 0.0, 0.0, 1);
        f.ask("b", 1.0, 0.0, 0.0, 1);
        f.release("a");
        assert!(!f.has("a") && f.has("b"));
        f.clear();
        assert!(f.is_empty());
        near(f.alpha(0.0), 0.0);
    }

    #[test]
    fn a_failed_start_takes_back_only_its_own_fade() {
        let mut f = Fades::default();
        f.ask("a", 1.0, 0.0, 0.0, 7);
        f.roll_back("a", 6);
        assert!(f.has("a"), "asked in another start");
        f.roll_back("a", 7);
        assert!(!f.has("a"));
    }

    /// What egui is given: one black rectangle over the screen at the strength
    /// asked for, and nothing when it is clear.
    #[test]
    fn the_cover_is_one_black_rectangle_or_nothing() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 360.0));
        let shapes = |alpha: f32| {
            let ctx = egui::Context::default();
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw, |ui| paint(ui, screen, alpha));
            output.textures_delta.clear();
            output
                .shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    egui::Shape::Rect(r) => Some((r.rect, r.fill)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert!(shapes(0.0).is_empty());
        assert!(shapes(f32::NAN).is_empty());
        let half = shapes(0.5);
        assert_eq!(half.len(), 1);
        assert_eq!(half[0].0, screen);
        assert_eq!(half[0].1, egui::Color32::from_black_alpha(128));
        assert_eq!(shapes(3.0)[0].1, egui::Color32::from_black_alpha(255));
    }
}
