const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

const BOUNCE_FRAMES: &[&str] = &["⢎⡰", "⢎⡡", "⢎⢑", "⢎⠱", "⢎⢱", "⢎⡱", "⢎⣑", "⢎⢍", "⠎⢡", "⢊⢁"];

const TONE_CYCLE_FRAMES: &[&str] = &["⠉", "⠛", "⠿", "⠶", "⠤", "⠤", "⠶", "⠿", "⠛", "⠉"];

const THINKING_SPINNER_FRAMES: &[&str] = &["⠸⠉", "⠘⠙", "⠈⠹", "⠀⠽", "⠠⠼", "⠰⠴", "⠸⠤", "⠸⠅"];

#[derive(Clone, Copy)]
pub enum ThinkingPattern {
    Spinner,
    Bounce,
    ToneCycle,
    ThinkingSpinner,
}

pub struct ThinkingAnimation {
    frames: &'static [&'static str],
    current: usize,
}

impl ThinkingAnimation {
    pub fn new(pattern: ThinkingPattern) -> Self {
        let frames = match pattern {
            ThinkingPattern::Spinner => SPINNER_FRAMES,
            ThinkingPattern::Bounce => BOUNCE_FRAMES,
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

    pub fn reset(&mut self) {
        self.current = 0;
    }
}
