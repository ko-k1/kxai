//! The `/login` and `/logout` panes (I-082 S8b): pick a provider by typing,
//! then give its key or base URL, as `koteli-cli login` takes them.

/// A provider the first step lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginChoice {
    /// The provider name; empty for "another OpenAI-compatible server".
    pub name: String,
    pub needs_key: bool,
    pub default_base_url: Option<String>,
    /// Already logged in: a new login replaces it.
    pub logged_in: bool,
}

/// One input of the second step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginField {
    pub label: &'static str,
    pub value: String,
    /// Shown as `•`, never in clear (an API key).
    pub secret: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginStep {
    /// Pick the provider; typing filters.
    Choose,
    /// Fill the chosen provider's fields.
    Fill {
        choice: LoginChoice,
        fields: Vec<LoginField>,
        focus: usize,
    },
}

/// What Enter asks the app to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginAction {
    Login {
        provider: String,
        key: Option<String>,
        base_url: Option<String>,
    },
    Logout {
        provider: String,
    },
}

/// The open pane: logging in, or logging out (`choices` are then the
/// logged-in providers and Enter forgets one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginPane {
    pub logout: bool,
    choices: Vec<LoginChoice>,
    pub query: String,
    pub selection: usize,
    pub step: LoginStep,
    /// Why the last Enter was refused, shown in the pane.
    pub error: Option<String>,
    /// Said under the list, e.g. that a remote daemon reads its own logins.
    pub note: Option<String>,
    /// The provider's server is asked whether it takes the login; until it
    /// answers only Esc does anything.
    pub checking: bool,
}

const KEY: &str = "API key";
const BASE_URL: &str = "Base URL";
const NAME: &str = "Provider name";

impl LoginPane {
    /// The login pane over `choices` (presets, then another server).
    pub fn login(mut choices: Vec<LoginChoice>) -> Self {
        choices.push(LoginChoice {
            name: String::new(),
            needs_key: false,
            default_base_url: None,
            logged_in: false,
        });
        Self::over(choices, false)
    }

    /// The logout pane over the logged-in providers.
    pub fn logout(logged_in: Vec<LoginChoice>) -> Self {
        Self::over(logged_in, true)
    }

    fn over(choices: Vec<LoginChoice>, logout: bool) -> Self {
        Self {
            logout,
            choices,
            query: String::new(),
            selection: 0,
            step: LoginStep::Choose,
            error: None,
            note: None,
            checking: false,
        }
    }

    /// The label a choice shows.
    pub fn label(choice: &LoginChoice) -> &str {
        if choice.name.is_empty() {
            "another OpenAI-compatible server…"
        } else {
            &choice.name
        }
    }

    /// The choices the query matches.
    pub fn visible(&self) -> Vec<&LoginChoice> {
        let query = self.query.to_lowercase();
        self.choices
            .iter()
            .filter(|choice| Self::label(choice).to_lowercase().contains(&query))
            .collect()
    }

    pub fn type_char(&mut self, character: char) {
        if self.checking {
            return;
        }
        self.error = None;
        match &mut self.step {
            LoginStep::Choose => {
                self.query.push(character);
                self.selection = 0;
            }
            LoginStep::Fill { fields, focus, .. } => fields[*focus].value.push(character),
        }
    }

    pub fn backspace(&mut self) {
        if self.checking {
            return;
        }
        self.error = None;
        match &mut self.step {
            LoginStep::Choose => {
                self.query.pop();
                self.selection = 0;
            }
            LoginStep::Fill { fields, focus, .. } => {
                fields[*focus].value.pop();
            }
        }
    }

    pub fn up(&mut self) {
        match &mut self.step {
            LoginStep::Choose => {
                let len = self.visible().len().max(1);
                self.selection = (self.selection + len - 1) % len;
            }
            LoginStep::Fill { fields, focus, .. } => {
                *focus = (*focus + fields.len() - 1) % fields.len();
            }
        }
    }

    pub fn down(&mut self) {
        match &mut self.step {
            LoginStep::Choose => {
                self.selection = (self.selection + 1) % self.visible().len().max(1);
            }
            LoginStep::Fill { fields, focus, .. } => *focus = (*focus + 1) % fields.len(),
        }
    }

    /// Esc: back to the list from a form; `true` when the pane should close.
    /// While a login is checked it only cancels that.
    pub fn escape(&mut self) -> bool {
        self.error = None;
        if std::mem::take(&mut self.checking) {
            return false;
        }
        match self.step {
            LoginStep::Fill { .. } => {
                self.step = LoginStep::Choose;
                false
            }
            LoginStep::Choose if !self.query.is_empty() => {
                self.query.clear();
                self.selection = 0;
                false
            }
            LoginStep::Choose => true,
        }
    }

    /// Enter: pick the provider, move to the next field, or ask for the
    /// login once the last field is filled.
    pub fn enter(&mut self) -> Option<LoginAction> {
        if self.checking {
            return None;
        }
        self.error = None;
        match &mut self.step {
            LoginStep::Choose => {
                let choice = self.visible().get(self.selection).copied()?.clone();
                if self.logout {
                    return Some(LoginAction::Logout {
                        provider: choice.name,
                    });
                }
                let fields = fields_for(&choice);
                self.step = LoginStep::Fill {
                    choice,
                    fields,
                    focus: 0,
                };
                None
            }
            LoginStep::Fill {
                choice,
                fields,
                focus,
            } => {
                if *focus + 1 < fields.len() {
                    *focus += 1;
                    return None;
                }
                let value = |label: &str| {
                    fields
                        .iter()
                        .find(|field| field.label == label)
                        .map(|field| field.value.trim().to_owned())
                        .filter(|value| !value.is_empty())
                };
                Some(LoginAction::Login {
                    provider: value(NAME).unwrap_or_else(|| choice.name.clone()),
                    key: value(KEY),
                    base_url: value(BASE_URL),
                })
            }
        }
    }
}

/// What a login asks for: a preset's key, a local server's base URL, or
/// another server's name, base URL, and optional key.
fn fields_for(choice: &LoginChoice) -> Vec<LoginField> {
    let field = |label, value: String, secret| LoginField {
        label,
        value,
        secret,
    };
    if choice.name.is_empty() {
        return vec![
            field(NAME, String::new(), false),
            field(BASE_URL, String::new(), false),
            field(KEY, String::new(), true),
        ];
    }
    if choice.needs_key {
        vec![field(KEY, String::new(), true)]
    } else {
        vec![field(
            BASE_URL,
            choice.default_base_url.clone().unwrap_or_default(),
            false,
        )]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presets() -> Vec<LoginChoice> {
        vec![
            LoginChoice {
                name: "groq".into(),
                needs_key: true,
                default_base_url: Some("https://api.groq.com/openai/v1".into()),
                logged_in: true,
            },
            LoginChoice {
                name: "lm-studio".into(),
                needs_key: false,
                default_base_url: Some("http://localhost:1234/v1".into()),
                logged_in: false,
            },
        ]
    }

    fn typed(pane: &mut LoginPane, text: &str) {
        text.chars().for_each(|character| pane.type_char(character));
    }

    #[test]
    fn a_preset_asks_for_its_key_and_logs_in() {
        let mut pane = LoginPane::login(presets());
        typed(&mut pane, "gr");
        assert_eq!(pane.visible().len(), 1);
        assert_eq!(pane.enter(), None);
        typed(&mut pane, "sk-secret");
        assert_eq!(
            pane.enter(),
            Some(LoginAction::Login {
                provider: "groq".into(),
                key: Some("sk-secret".into()),
                base_url: None,
            })
        );
    }

    #[test]
    fn a_local_server_offers_its_default_base_url_to_edit() {
        let mut pane = LoginPane::login(presets());
        typed(&mut pane, "studio");
        pane.enter();
        for _ in "localhost:1234/v1".chars() {
            pane.backspace();
        }
        typed(&mut pane, "192.168.0.200:1234/v1");
        assert_eq!(
            pane.enter(),
            Some(LoginAction::Login {
                provider: "lm-studio".into(),
                key: None,
                base_url: Some("http://192.168.0.200:1234/v1".into()),
            })
        );
    }

    #[test]
    fn another_server_asks_name_url_and_key_in_turn() {
        let mut pane = LoginPane::login(presets());
        typed(&mut pane, "another");
        pane.enter();
        typed(&mut pane, "kilo");
        assert_eq!(pane.enter(), None, "to the base URL");
        typed(&mut pane, "https://api.kilo.ai/api/gateway");
        assert_eq!(pane.enter(), None, "to the key");
        typed(&mut pane, "k");
        assert_eq!(
            pane.enter(),
            Some(LoginAction::Login {
                provider: "kilo".into(),
                key: Some("k".into()),
                base_url: Some("https://api.kilo.ai/api/gateway".into()),
            })
        );
    }

    #[test]
    fn esc_steps_back_then_clears_then_closes() {
        let mut pane = LoginPane::login(presets());
        typed(&mut pane, "groq");
        pane.enter();
        assert!(!pane.escape());
        assert_eq!(pane.step, LoginStep::Choose);
        assert!(!pane.escape());
        assert!(pane.query.is_empty());
        assert!(pane.escape());
    }

    #[test]
    fn logout_forgets_the_chosen_provider() {
        let mut pane = LoginPane::logout(presets());
        pane.down();
        assert_eq!(
            pane.enter(),
            Some(LoginAction::Logout {
                provider: "lm-studio".into()
            })
        );
    }
}
