const FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub(crate) struct Spinner {
    current: usize,
}

impl Spinner {
    pub(crate) fn new() -> Self {
        Self { current: 0 }
    }

    pub(crate) fn advance(&mut self) -> &str {
        let frame = FRAMES[self.current];
        self.current = (self.current + 1) % FRAMES.len();
        frame
    }
}
