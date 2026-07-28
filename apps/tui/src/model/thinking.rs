use std::time::Duration;

const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const TONE_CYCLE_FRAMES: &[&str] = &["⠉", "⠛", "⠿", "⠶", "⠤", "⠤", "⠶", "⠿", "⠛", "⠉"];
const THINKING_SPINNER_FRAMES: &[&str] = &["⠸⠉", "⠘⠙", "⠈⠹", "⠀⠽", "⠠⠼", "⠰⠴", "⠸⠤", "⠸⠅"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThinkingPattern {
    Spinner,
    ToneCycle,
    ThinkingSpinner,
}

#[derive(Debug, Clone)]
pub struct ThinkingAnimation {
    frames: &'static [&'static str],
    current: usize,
    elapsed: Duration,
}

impl ThinkingAnimation {
    pub fn new(pattern: ThinkingPattern) -> Self {
        let frames = match pattern {
            ThinkingPattern::Spinner => SPINNER_FRAMES,
            ThinkingPattern::ToneCycle => TONE_CYCLE_FRAMES,
            ThinkingPattern::ThinkingSpinner => THINKING_SPINNER_FRAMES,
        };
        Self {
            frames,
            current: 0,
            elapsed: Duration::ZERO,
        }
    }

    pub fn advance(&mut self) -> &str {
        let frame = self.frames[self.current];
        self.current = (self.current + 1) % self.frames.len();
        frame
    }

    pub fn current(&self) -> &str {
        self.frames[self.current]
    }

    pub fn advance_elapsed(&mut self, elapsed: Duration) -> bool {
        const FRAME_CADENCE: Duration = Duration::from_millis(100);
        self.elapsed = self.elapsed.saturating_add(elapsed);
        let steps = self.elapsed.as_nanos() / FRAME_CADENCE.as_nanos();
        if steps == 0 {
            return false;
        }
        self.elapsed =
            Duration::from_nanos((self.elapsed.as_nanos() % FRAME_CADENCE.as_nanos()) as u64);
        self.current = (self.current + steps as usize) % self.frames.len();
        true
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{ThinkingAnimation, ThinkingPattern};

    #[test]
    fn advance_wraps_to_the_first_frame() {
        let mut animation = ThinkingAnimation::new(ThinkingPattern::ThinkingSpinner);
        let first = animation.current().to_owned();
        for _ in 0..8 {
            animation.advance();
        }
        assert_eq!(animation.current(), first);
    }

    #[test]
    fn elapsed_animation_preserves_cadence_and_skips_missed_steps() {
        let mut animation = ThinkingAnimation::new(ThinkingPattern::Spinner);
        assert!(!animation.advance_elapsed(Duration::from_millis(99)));
        assert_eq!(animation.current(), "⠋");
        assert!(animation.advance_elapsed(Duration::from_millis(1)));
        assert_eq!(animation.current(), "⠙");
        assert!(animation.advance_elapsed(Duration::from_millis(900)));
        assert_eq!(animation.current(), "⠋");
    }
}
