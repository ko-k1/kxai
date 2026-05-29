use crate::model::FocusField;

pub struct SubmitForm {
    pub description: String,
    pub targets: String,
    pub focus_field: FocusField,
}

impl SubmitForm {
    pub fn new() -> Self {
        Self {
            description: String::new(),
            targets: String::new(),
            focus_field: FocusField::Description,
        }
    }

    pub fn reset(&mut self) {
        self.description.clear();
        self.targets.clear();
        self.focus_field = FocusField::Description;
    }

    pub fn toggle_focus(&mut self) {
        self.focus_field = match self.focus_field {
            FocusField::Description => FocusField::Targets,
            FocusField::Targets => FocusField::Description,
        };
    }

    pub fn pop_char(&mut self) {
        match self.focus_field {
            FocusField::Description => {
                self.description.pop();
            }
            FocusField::Targets => {
                self.targets.pop();
            }
        }
    }

    pub fn push_char(&mut self, c: char) {
        match self.focus_field {
            FocusField::Description => self.description.push(c),
            FocusField::Targets => self.targets.push(c),
        }
    }

    pub fn push_str(&mut self, s: &str) {
        match self.focus_field {
            FocusField::Description => self.description.push_str(s),
            FocusField::Targets => self.targets.push_str(s),
        }
    }
}
