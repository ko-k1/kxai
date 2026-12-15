//! Short one-shot motions a pane plays after a key or a turn's moment
//! (a call settling, the turn ending, a prompt opening): each runs for a
//! fixed length on the frame clock, eases out, and ends. Nothing here loops,
//! so the runtime draws fast frames only while one plays.

use std::time::Duration;

use ratatui::text::Line;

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
/// A tool call that just settled: its heading lit in its outcome's tint,
/// settling to none, and its mark settling from bright to its colour.
pub const CALL_LANDING: Duration = Duration::from_millis(450);
/// A turn's footer fading in as the turn ends.
pub const TURN_SETTLE: Duration = Duration::from_millis(300);
/// A tab's mark for a turn that ended out of sight, landing bright.
pub const MARK_POP: Duration = Duration::from_millis(450);
/// An approval prompt opening: its border fades in over the first third
/// and its title's shimmer sweeps once over the whole.
pub const PROMPT_INTRO: Duration = Duration::from_millis(450);
/// The chosen answer's tint moving from one button to the next.
pub const CHOICE_SLIDE: Duration = Duration::from_millis(150);
/// A finished thought folding its body away.
pub const THOUGHT_FOLD: Duration = Duration::from_millis(250);

/// A row just added to a live transcript (a sent prompt, an answer, a
/// thought, a tool call) fading in.
pub const ENTRY_ARRIVAL: Duration = Duration::from_millis(140);
/// The most rows that can be arriving at once; older ones end first.
pub const MAX_ARRIVALS: usize = 16;

/// The most calls that can be landing at once; older ones end first.
///
/// WHY a bound: every running landing tints a row each frame, and a turn
/// that settles many parallel calls at once lands them in one frame anyway.
pub const MAX_LANDINGS: usize = 16;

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

/// A tool call that just settled, by its entry in the chat's transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Landing {
    pub entry: usize,
    pub succeeded: bool,
    pub motion: Motion,
}

/// A finished thought folding away: the body rows it showed below its
/// heading on the last frame, which shrink from the bottom and fade.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThoughtFold {
    pub entry: usize,
    pub rows: Vec<Line<'static>>,
    pub motion: Motion,
}

impl ThoughtFold {
    /// Body rows still shown below the heading: all at the start, none at
    /// the end, so the rows under the thought rise instead of jumping.
    pub fn shown_rows(&self) -> usize {
        let left = 1.0 - self.motion.eased();
        ((self.rows.len() as f64) * left).ceil() as usize
    }
}

/// The motions a chat pane plays over its transcript, its tab, its approval
/// prompt, and the bar in the composer's place. Each ends by itself; an
/// ended one is dropped.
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
    /// Tool calls that just settled, oldest first, at most `MAX_LANDINGS`.
    pub landings: Vec<Landing>,
    /// The turn just ended: its footer's entry fades in.
    pub turn_settle: Option<(usize, Motion)>,
    /// The tab's mark for a turn that ended out of sight just appeared.
    pub mark_pop: Option<Motion>,
    /// An approval prompt just opened.
    pub prompt_intro: Option<Motion>,
    /// The chosen answer just moved, from the button it left.
    pub choice_slide: Option<(usize, Motion)>,
    /// A finished thought is folding its body away.
    pub thought_fold: Option<ThoughtFold>,
    /// Entries just added to the live transcript, each fading in, oldest
    /// first, at most `MAX_ARRIVALS`.
    pub arrivals: Vec<(usize, Motion)>,
}

impl PaneMotion {
    pub fn is_running(&self) -> bool {
        self.motions().any(|motion| motion.is_running())
    }

    /// Land a settled call, ending the oldest landing past `MAX_LANDINGS`.
    pub fn land(&mut self, entry: usize, succeeded: bool) {
        if self.landings.len() >= MAX_LANDINGS {
            self.landings.remove(0);
        }
        self.landings.push(Landing {
            entry,
            succeeded,
            motion: Motion::new(CALL_LANDING),
        });
    }

    /// Fade in entry `entry`, ending the oldest arrival past `MAX_ARRIVALS`.
    pub fn arrive(&mut self, entry: usize) {
        if self.arrivals.len() >= MAX_ARRIVALS {
            self.arrivals.remove(0);
        }
        self.arrivals.push((entry, Motion::new(ENTRY_ARRIVAL)));
    }

    /// The landing of entry `entry`, if it still plays.
    #[cfg(test)]
    pub fn landing(&self, entry: usize) -> Option<&Landing> {
        self.landings
            .iter()
            .rev()
            .find(|landing| landing.entry == entry)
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
        self.landings.retain(|landing| !ended(&landing.motion));
        self.arrivals.retain(|(_, motion)| !ended(motion));
        if self
            .turn_settle
            .as_ref()
            .is_some_and(|(_, motion)| ended(motion))
        {
            self.turn_settle = None;
        }
        if self.mark_pop.as_ref().is_some_and(ended) {
            self.mark_pop = None;
        }
        if self.prompt_intro.as_ref().is_some_and(ended) {
            self.prompt_intro = None;
        }
        if self
            .choice_slide
            .as_ref()
            .is_some_and(|(_, motion)| ended(motion))
        {
            self.choice_slide = None;
        }
        if self
            .thought_fold
            .as_ref()
            .is_some_and(|fold| ended(&fold.motion))
        {
            self.thought_fold = None;
        }
    }

    fn motions(&self) -> impl Iterator<Item = &Motion> {
        [
            self.bar_intro.as_ref(),
            self.match_pulse.as_ref(),
            self.no_match.as_ref(),
            self.copy_flash.as_ref().map(|(_, motion)| motion),
            self.turn_settle.as_ref().map(|(_, motion)| motion),
            self.mark_pop.as_ref(),
            self.prompt_intro.as_ref(),
            self.choice_slide.as_ref().map(|(_, motion)| motion),
            self.thought_fold.as_ref().map(|fold| &fold.motion),
        ]
        .into_iter()
        .flatten()
        .chain(self.landings.iter().map(|landing| &landing.motion))
        .chain(self.arrivals.iter().map(|(_, motion)| motion))
    }

    fn motions_mut(&mut self) -> impl Iterator<Item = &mut Motion> {
        [
            self.bar_intro.as_mut(),
            self.match_pulse.as_mut(),
            self.no_match.as_mut(),
            self.copy_flash.as_mut().map(|(_, motion)| motion),
            self.turn_settle.as_mut().map(|(_, motion)| motion),
            self.mark_pop.as_mut(),
            self.prompt_intro.as_mut(),
            self.choice_slide.as_mut().map(|(_, motion)| motion),
            self.thought_fold.as_mut().map(|fold| &mut fold.motion),
        ]
        .into_iter()
        .flatten()
        .chain(self.landings.iter_mut().map(|landing| &mut landing.motion))
        .chain(self.arrivals.iter_mut().map(|(_, motion)| motion))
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
    fn landings_play_side_by_side_and_end_by_themselves() {
        let mut pane = PaneMotion::default();
        pane.land(3, true);
        pane.advance(FRAME);
        pane.advance(Duration::from_millis(200));
        pane.land(5, false);
        assert_eq!(pane.landings.len(), 2);
        assert!(pane.landing(3).is_some_and(|landing| landing.succeeded));
        assert!(pane.landing(5).is_some_and(|landing| !landing.succeeded));

        pane.advance(CALL_LANDING - Duration::from_millis(200));
        assert!(pane.landing(3).is_none(), "the first ended");
        assert!(pane.landing(5).is_some(), "the second still plays");
        pane.advance(CALL_LANDING);
        assert_eq!(pane, PaneMotion::default());
    }

    #[test]
    fn landings_beyond_the_bound_end_the_oldest() {
        let mut pane = PaneMotion::default();
        for entry in 0..MAX_LANDINGS + 3 {
            pane.land(entry, true);
        }
        assert_eq!(pane.landings.len(), MAX_LANDINGS);
        assert!(pane.landing(0).is_none() && pane.landing(2).is_none());
        assert!(pane.landing(MAX_LANDINGS + 2).is_some());
    }

    #[test]
    fn a_folding_thought_shows_fewer_rows_until_none() {
        let mut fold = ThoughtFold {
            entry: 1,
            rows: vec![Line::from("a"); 8],
            motion: Motion::new(THOUGHT_FOLD),
        };
        fold.motion.advance(FRAME);
        assert_eq!(fold.shown_rows(), 8, "whole at the start");
        fold.motion.advance(THOUGHT_FOLD / 4);
        let early = fold.shown_rows();
        assert!((1..8).contains(&early), "{early}");
        fold.motion.advance(THOUGHT_FOLD / 4);
        assert!(fold.shown_rows() < early, "still shrinking");
        fold.motion.advance(THOUGHT_FOLD);
        assert_eq!(fold.shown_rows(), 0, "none at the end");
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
            turn_settle: Some((4, Motion::new(TURN_SETTLE))),
            mark_pop: Some(Motion::new(MARK_POP)),
            prompt_intro: Some(Motion::new(PROMPT_INTRO)),
            choice_slide: Some((0, Motion::new(CHOICE_SLIDE))),
            thought_fold: Some(ThoughtFold {
                entry: 2,
                rows: vec![Line::from("body")],
                motion: Motion::new(THOUGHT_FOLD),
            }),
            ..PaneMotion::default()
        };
        pane.land(6, true);
        assert!(pane.finish());
        assert_eq!(pane, PaneMotion::default());
        assert!(!pane.finish(), "nothing left to finish");
    }
}
