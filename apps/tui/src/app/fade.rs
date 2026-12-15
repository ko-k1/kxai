//! Fades for the TUI's standard surfaces. A layer (a list, an overlay, the
//! toasts, the busy row) fades in as it opens and out as it closes; the
//! whole screen cross-fades when what it shows changes (another screen,
//! tab, session, or pane). Each fade plays once on the frame clock and
//! ends, so the runtime draws fast frames only while one plays.

use std::time::Duration;

use ratatui::buffer::{Buffer, Cell};

use super::Motion;
use crate::model::Mode;
use crate::model::chat::ChatTabId;

/// A layer opening: its cells fade in from what was under them.
pub const LAYER_FADE_IN: Duration = Duration::from_millis(120);
/// A layer closing: the cells it last showed fade into what is under them
/// now. Shorter than the fade in: what closes was already read.
pub const LAYER_FADE_OUT: Duration = Duration::from_millis(90);
/// The last frame cross-fading into a new screen, tab, or session.
pub const SCREEN_FADE: Duration = Duration::from_millis(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FadeDirection {
    In,
    Out,
}

/// One surface's fade: what it showed on its last frame and the fade
/// playing, if any.
#[derive(Default)]
pub struct FadeLayer {
    /// The cells the layer changed on its last frame, as they showed:
    /// what a fade out starts from.
    pub cells: Vec<(u16, u16, Cell)>,
    /// Whether it drew anything on the frame it was last seen on.
    pub drawn: bool,
    /// The frame it was last seen on. WHY: a pane skipped for a frame (a
    /// hidden tab, another screen) must not fade what it showed long ago.
    pub seen: u64,
    pub fade: Option<(FadeDirection, Motion)>,
}

impl FadeLayer {
    pub fn is_running(&self) -> bool {
        self.fade.is_some_and(|(_, motion)| motion.is_running())
    }

    /// Run the fade `step` further. Returns whether it was running.
    pub fn advance(&mut self, step: Duration) -> bool {
        self.fade
            .as_mut()
            .is_some_and(|(_, motion)| motion.advance(step))
    }

    /// End the fade at once. Returns whether it was running.
    pub fn finish(&mut self) -> bool {
        match &mut self.fade {
            Some((_, motion)) if motion.is_running() => {
                motion.finish();
                true
            }
            _ => false,
        }
    }
}

/// A chat pane's layers, each over the frame drawn before it.
#[derive(Default)]
pub struct PaneFades {
    /// Help, about, and the pickers (agent, model, theme, login, sessions).
    pub overlays: FadeLayer,
    /// The slash, `@` mention, and `Ctrl+R` history lists over the composer.
    pub lists: FadeLayer,
    /// The toasts and the `/btw` side panel.
    pub notices: FadeLayer,
    /// The row that says the turn is running.
    pub busy: FadeLayer,
    /// The messages queued above the composer.
    pub queue: FadeLayer,
    /// A tool prompt: it only fades out, its own intro fades it in.
    pub prompt: FadeLayer,
    /// The Find and Transcript bars: they only fade out, their intro fades
    /// them in.
    pub bar: FadeLayer,
    /// The jump-to-latest button on a scrolled-back transcript.
    pub jump: FadeLayer,
}

impl PaneFades {
    fn layers(&self) -> [&FadeLayer; 8] {
        [
            &self.overlays,
            &self.lists,
            &self.notices,
            &self.busy,
            &self.queue,
            &self.prompt,
            &self.bar,
            &self.jump,
        ]
    }

    fn layers_mut(&mut self) -> [&mut FadeLayer; 8] {
        [
            &mut self.overlays,
            &mut self.lists,
            &mut self.notices,
            &mut self.busy,
            &mut self.queue,
            &mut self.prompt,
            &mut self.bar,
            &mut self.jump,
        ]
    }

    pub fn is_running(&self) -> bool {
        self.layers().iter().any(|layer| layer.is_running())
    }

    pub fn advance(&mut self, step: Duration) -> bool {
        self.layers_mut()
            .into_iter()
            .fold(false, |any, layer| layer.advance(step) | any)
    }

    pub fn finish(&mut self) -> bool {
        self.layers_mut()
            .into_iter()
            .fold(false, |any, layer| layer.finish() | any)
    }
}

/// What the whole screen shows: when it changes between two frames, the
/// last frame cross-fades into the new one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneKey {
    pub mode: Mode,
    /// The disconnected or connect screen in place of a task view.
    pub disconnected: bool,
    pub tab: Option<ChatTabId>,
    pub session: Option<uuid::Uuid>,
    /// The agent shown in the transcript's place.
    pub agent: Option<String>,
    /// The new-session page, which the first sent prompt replaces.
    pub welcome: bool,
    pub sidebar: bool,
    pub shell: bool,
}

/// The cross-fade from the last frame into a new scene.
#[derive(Default)]
pub struct ScreenFade {
    pub scene: Option<SceneKey>,
    /// The frame drawn last, as it showed.
    pub last: Option<Buffer>,
    /// The frame the cross-fade starts from.
    pub from: Option<Buffer>,
    pub motion: Option<Motion>,
}

impl ScreenFade {
    pub fn is_running(&self) -> bool {
        self.motion.is_some_and(|motion| motion.is_running())
    }
}

/// Fades outside any one chat pane, and the frame count the layers use to
/// notice a pane that was not drawn.
#[derive(Default)]
pub struct Fades {
    /// Whether the runtime's frame clock drives the frames, which it does
    /// only while the terminal has focus. WHY: a fade moves only as that
    /// clock advances it, so a frame drawn without it (an unfocused
    /// terminal, a test) shows every surface as it settles.
    pub live: bool,
    frame: u64,
    pub screen: ScreenFade,
    /// The preferences overlay.
    pub preferences: FadeLayer,
}

impl Fades {
    /// Count a frame about to be drawn. Returns its number, 0 without the
    /// frame clock, which draws every surface without fading.
    ///
    /// WHY count frames without the clock too: a layer must see them as a
    /// gap, or one opened while the terminal was unfocused fades in again
    /// once it regains focus.
    pub fn begin_frame(&mut self) -> u64 {
        self.frame += 1;
        if self.live { self.frame } else { 0 }
    }

    /// The number of the frame being drawn, 0 without the frame clock.
    pub fn frame(&self) -> u64 {
        if self.live { self.frame } else { 0 }
    }

    pub fn is_running(&self) -> bool {
        self.screen.is_running() || self.preferences.is_running()
    }

    pub fn advance(&mut self, step: Duration) -> bool {
        let screen = self
            .screen
            .motion
            .as_mut()
            .is_some_and(|motion| motion.advance(step));
        self.preferences.advance(step) | screen
    }

    pub fn finish(&mut self) -> bool {
        let screen = match &mut self.screen.motion {
            Some(motion) if motion.is_running() => {
                motion.finish();
                true
            }
            _ => false,
        };
        self.preferences.finish() | screen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_advances_and_finishes_every_layer() {
        let mut fades = PaneFades::default();
        assert!(!fades.is_running());
        fades.lists.fade = Some((FadeDirection::In, Motion::new(LAYER_FADE_IN)));
        fades.busy.fade = Some((FadeDirection::Out, Motion::new(LAYER_FADE_OUT)));
        assert!(fades.is_running());
        assert!(
            fades.advance(Duration::from_millis(16)),
            "a fresh step still counts"
        );
        assert!(fades.advance(LAYER_FADE_OUT));
        assert!(fades.lists.is_running(), "the longer fade in still plays");
        assert!(!fades.busy.is_running());
        assert!(fades.finish());
        assert!(!fades.is_running());
        assert!(!fades.finish(), "nothing left to finish");
    }

    #[test]
    fn frames_without_the_clock_still_count() {
        let mut fades = Fades {
            live: true,
            ..Fades::default()
        };
        assert_eq!(fades.begin_frame(), 1);
        fades.live = false;
        assert_eq!(fades.begin_frame(), 0, "no fade without the clock");
        assert_eq!(fades.frame(), 0);
        fades.live = true;
        assert_eq!(fades.begin_frame(), 3, "a layer sees the gap");
        assert_eq!(fades.frame(), 3);
    }

    #[test]
    fn the_screen_and_preferences_fades_advance_and_finish() {
        let mut fades = Fades::default();
        fades.screen.motion = Some(Motion::new(SCREEN_FADE));
        assert!(fades.is_running());
        assert!(fades.advance(Duration::from_millis(16)));
        assert!(fades.finish());
        assert!(!fades.is_running());
    }
}
