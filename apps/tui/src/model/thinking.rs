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
}

impl ThinkingAnimation {
    pub fn new(pattern: ThinkingPattern) -> Self {
        let frames = match pattern {
            ThinkingPattern::Spinner => SPINNER_FRAMES,
            ThinkingPattern::ToneCycle => TONE_CYCLE_FRAMES,
            ThinkingPattern::ThinkingSpinner => THINKING_SPINNER_FRAMES,
        };
        Self { frames, current: 0 }
    }

    pub fn advance(&mut self) -> &str {
        let frame = self.frames[self.current];
        self.current = (self.current + 1) % self.frames.len();
        frame
    }

    pub fn current(&self) -> &str {
        self.frames[self.current]
    }
}

#[cfg(test)]
mod tests {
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
}
