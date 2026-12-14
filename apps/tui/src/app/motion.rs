//! Short one-shot motions a pane plays after a key: each runs for a fixed
//! length on the frame clock, eases out, and ends. Nothing here loops, so
//! the runtime draws fast frames only while one plays.

use std::time::Duration;

use crate::render::Anchor;

/// A bar taking the composer's place: its text fades in over the first
/// third and its name's shimmer sweeps once over the whole.
pub const BAR_INTRO: Duration = Duration::from_millis(450);
/// The current search match landing bright and settling.
pub const MATCH_PULSE: Duration = Duration::from_millis(450);
/// The count of a search that found nothing flashing once.
pub const NO_MATCH_FLASH: Duration = Duration::from_millis(300);
/// The text `y` copied, flashing as it fades.
pub const COPY_FLASH: Duration = Duration::from_millis(400);

/// A one-shot motion: how far it has run of its length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Motion {
    elapsed: Duration,
    length: Duration,
    /// Started since the last advance, which skips its step.
    ///
    /// WHY: the runtime measures a step from its last fast frame, which can
    /// lie minutes back when a key starts a motion in an idle pane; that
    /// step would end the motion before its first frame shows.
    fresh: bool,
}

impl Motion {
    pub const fn new(length: Duration) -> Self {
        Self {
            elapsed: Duration::ZERO,
            length,
            fresh: true,
        }
    }

    /// Run `step` further. Returns whether it was running before, so its
    /// frame changed.
    pub fn advance(&mut self, step: Duration) -> bool {
        if !self.is_running() {
            return false;
        }
        if std::mem::take(&mut self.fresh) {
            return true;
        }
        self.elapsed = self.elapsed.saturating_add(step).min(self.length);
        true
    }

    /// Jump to the end, as an unfocused terminal shows it.
    pub fn finish(&mut self) {
        self.elapsed = self.length;
        self.fresh = false;
    }

    pub fn is_running(&self) -> bool {
        self.elapsed < self.length
    }

    /// The share of its length run so far, from 0 to 1.
    pub fn linear(&self) -> f64 {
        if self.length.is_zero() {
            return 1.0;
        }
        (self.elapsed.as_secs_f64() / self.length.as_secs_f64()).clamp(0.0, 1.0)
    }

    /// `linear` eased out (cubic): fast at first, settling at the end.
    pub fn eased(&self) -> f64 {
        ease_out(self.linear())
    }

    /// The eased progress of the part that ends at `share` of the length,
    /// 1 from there on.
    pub fn eased_until(&self, share: f64) -> f64 {
        if share <= 0.0 {
            return 1.0;
        }
        ease_out((self.linear() / share).min(1.0))
    }
}

fn ease_out(t: f64) -> f64 {
    1.0 - (1.0 - t).powi(3)
}

/// The motions a chat pane plays over its transcript and the bar in the
/// composer's place. Each ends by itself; an ended one is dropped.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaneMotion {
    /// A bar just took the composer's place.
    pub bar_intro: Option<Motion>,
    /// The current search match just moved.
    pub match_pulse: Option<Motion>,
    /// The search just stopped finding anything.
    pub no_match: Option<Motion>,
    /// The text `y` just copied, as a selection's range.
    pub copy_flash: Option<((Anchor, Anchor), Motion)>,
}

impl PaneMotion {
    pub fn is_running(&self) -> bool {
        self.motions().any(|motion| motion.is_running())
    }

    /// Run every motion `step` further and drop the ended ones. Returns
    /// whether any was running, so the pane needs a frame.
    pub fn advance(&mut self, step: Duration) -> bool {
        let mut changed = false;
        for motion in self.motions_mut() {
            changed |= motion.advance(step);
        }
        self.drop_ended();
        changed
    }

    /// End every motion at once. Returns whether any was running.
    pub fn finish(&mut self) -> bool {
        let running = self.is_running();
        for motion in self.motions_mut() {
            motion.finish();
        }
        self.drop_ended();
        running
    }

    fn drop_ended(&mut self) {
        let ended = |motion: &Motion| !motion.is_running();
        if self.bar_intro.as_ref().is_some_and(ended) {
            self.bar_intro = None;
        }
        if self.match_pulse.as_ref().is_some_and(ended) {
            self.match_pulse = None;
        }
        if self.no_match.as_ref().is_some_and(ended) {
            self.no_match = None;
        }
        if self
            .copy_flash
            .as_ref()
            .is_some_and(|(_, motion)| ended(motion))
        {
            self.copy_flash = None;
        }
    }

    fn motions(&self) -> impl Iterator<Item = &Motion> {
        [
            self.bar_intro.as_ref(),
            self.match_pulse.as_ref(),
            self.no_match.as_ref(),
            self.copy_flash.as_ref().map(|(_, motion)| motion),
        ]
        .into_iter()
        .flatten()
    }

    fn motions_mut(&mut self) -> impl Iterator<Item = &mut Motion> {
        [
            self.bar_intro.as_mut(),
            self.match_pulse.as_mut(),
            self.no_match.as_mut(),
            self.copy_flash.as_mut().map(|(_, motion)| motion),
        ]
        .into_iter()
        .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_millis(16);

    #[test]
    fn a_motion_skips_the_step_it_started_in_then_runs_to_its_end() {
        let mut motion = Motion::new(Duration::from_millis(100));
        assert!(motion.advance(Duration::from_secs(600)), "a long idle step");
        assert_eq!(motion.linear(), 0.0, "skipped, not ended");

        assert!(motion.advance(Duration::from_millis(50)));
        assert_eq!(motion.linear(), 0.5);
        assert!(motion.eased() > 0.5, "eased out: ahead at the middle");

        assert!(motion.advance(Duration::from_millis(80)));
        assert!(!motion.is_running());
        assert_eq!((motion.linear(), motion.eased()), (1.0, 1.0));
        assert!(!motion.advance(FRAME), "an ended motion asks for no frame");
    }

    #[test]
    fn eased_until_ends_its_part_early() {
        let mut motion = Motion::new(Duration::from_millis(300));
        motion.advance(FRAME);
        assert_eq!(motion.eased_until(1.0 / 3.0), 0.0);
        motion.advance(Duration::from_millis(100));
        assert!((motion.eased_until(1.0 / 3.0) - 1.0).abs() < 1e-9);
        assert!(motion.eased() < 1.0, "the whole still runs");
    }

    #[test]
    fn a_pane_drops_ended_motions_and_reports_frames_only_while_one_runs() {
        let mut pane = PaneMotion {
            bar_intro: Some(Motion::new(BAR_INTRO)),
            no_match: Some(Motion::new(NO_MATCH_FLASH)),
            ..PaneMotion::default()
        };
        assert!(pane.is_running());
        assert!(pane.advance(FRAME));
        assert!(pane.advance(NO_MATCH_FLASH));
        assert!(pane.no_match.is_none(), "the short one ended");
        assert!(pane.bar_intro.is_some());

        assert!(pane.advance(BAR_INTRO));
        assert_eq!(pane, PaneMotion::default());
        assert!(!pane.is_running());
        assert!(!pane.advance(FRAME));
    }

    #[test]
    fn finishing_a_pane_ends_every_motion_at_once() {
        let mut pane = PaneMotion {
            match_pulse: Some(Motion::new(MATCH_PULSE)),
            copy_flash: Some((
                (
                    Anchor {
                        block: 0,
                        offset: 0,
                    },
                    Anchor {
                        block: 0,
                        offset: 3,
                    },
                ),
                Motion::new(COPY_FLASH),
            )),
            ..PaneMotion::default()
        };
        assert!(pane.finish());
        assert_eq!(pane, PaneMotion::default());
        assert!(!pane.finish(), "nothing left to finish");
    }
}
