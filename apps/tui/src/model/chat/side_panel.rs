//! The `/btw` panel (I-094 S3, ADR-0022 Decisions 1 and 2): the side
//! questions asked in a tab since the panel opened, each with its answer,
//! shown apart from the transcript and never added to the session.

/// One side question and its answer so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideExchange {
    pub question: String,
    pub answer: String,
    /// The daemon answered it: it goes with a follow-up. A refused or
    /// unfinished one does not.
    pub answered: bool,
}

/// The open `/btw` panel of a tab.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SidePanel {
    pub exchanges: Vec<SideExchange>,
    /// A question is being answered: the last exchange is filling in.
    pub waiting: bool,
}

impl SidePanel {
    /// The answered exchanges, oldest first, which the next question is
    /// sent with.
    pub fn history(&self) -> Vec<(String, String)> {
        self.exchanges
            .iter()
            .filter(|exchange| exchange.answered)
            .map(|exchange| (exchange.question.clone(), exchange.answer.clone()))
            .collect()
    }

    /// Start answering `question`.
    pub fn ask(&mut self, question: String) {
        self.exchanges.push(SideExchange {
            question,
            answer: String::new(),
            answered: false,
        });
        self.waiting = true;
    }

    /// Add `text` to the answer being made.
    pub fn stream(&mut self, text: &str) {
        if let Some(exchange) = self.exchanges.last_mut().filter(|_| self.waiting) {
            exchange.answer.push_str(text);
        }
    }

    /// The question in progress got `answer`, or was refused with the error.
    pub fn settle(&mut self, answer: Result<String, String>) {
        if let Some(exchange) = self.exchanges.last_mut().filter(|_| self.waiting) {
            match answer {
                Ok(answer) => {
                    exchange.answer = answer;
                    exchange.answered = true;
                }
                Err(error) => exchange.answer = format!("Not answered: {error}"),
            }
        }
        self.waiting = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_answered_exchanges_go_with_a_follow_up() {
        let mut panel = SidePanel::default();
        panel.ask("which files?".into());
        panel.stream("src/a.rs ");
        panel.stream("so far");
        assert_eq!(panel.exchanges[0].answer, "src/a.rs so far");
        assert!(panel.history().is_empty(), "not until it is answered");
        panel.settle(Ok("src/a.rs so far".into()));

        panel.ask("and now?".into());
        panel.settle(Err("this kotelid cannot answer a side question".into()));

        assert!(!panel.waiting);
        assert_eq!(
            panel.history(),
            vec![("which files?".to_owned(), "src/a.rs so far".to_owned())]
        );
        assert!(panel.exchanges[1].answer.starts_with("Not answered: "));
    }
}
