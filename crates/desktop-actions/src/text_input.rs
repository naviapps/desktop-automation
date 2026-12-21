use crate::{
    ActionInput, ActionKind, InputForm, InputShape, Platform,
    plan::{ActionRejection, check_text_action},
};
use serde::{Deserialize, Serialize};

/// Observations are provided by the caller. Evaluation never lists apps, reads files or posts input.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TextInputRequest {
    pub identifier: String,
    pub value: String,
    pub platform: Platform,
    pub shortcuts: Option<Vec<String>>,
    pub directory_exists: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TextInputIssue {
    InvalidInput,
    UnsupportedPlatform,
    InvalidUrl,
    InvalidKeyboardShortcut,
    DirectoryUnavailable,
    ShortcutNotFound,
    AmbiguousShortcut,
}

/// Drafts remain caller-owned. These values are proposals for an explicit confirmation only.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextInputEvaluation {
    pub normalized_value: String,
    pub confirmed_value: String,
    pub issue: Option<TextInputIssue>,
    pub can_confirm: bool,
}

impl TextInputRequest {
    /// Returns None when the identifier is unknown or describes a non-text input form.
    pub fn evaluate(self) -> Option<TextInputEvaluation> {
        self.evaluate_with_directory_lookup(|_| None)
    }

    /// Observe the normalized path of a valid folder request if no observation was supplied.
    /// The lookup runs at most once. None leaves directory availability unobserved.
    pub fn evaluate_with_directory_lookup(
        self,
        lookup: impl FnOnce(&str) -> Option<bool>,
    ) -> Option<TextInputEvaluation> {
        evaluate_text_input(
            ActionKind::from_identifier(&self.identifier)?,
            &self.value,
            self.platform,
            self.shortcuts
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(String::as_str),
            |path| self.directory_exists.or_else(|| lookup(path)),
        )
    }
}

/// Evaluate borrowed draft text and observed Shortcut names for a text action.
/// An empty iterator leaves the Shortcut list unobserved. The directory lookup
/// runs at most once with the normalized path of a valid folder request.
pub fn evaluate_text_input<'a>(
    kind: ActionKind,
    value: &str,
    platform: Platform,
    shortcuts: impl Iterator<Item = &'a str> + Clone,
    lookup: impl FnOnce(&str) -> Option<bool>,
) -> Option<TextInputEvaluation> {
    let descriptor = kind.descriptor();
    if descriptor.input_descriptor.shape != InputShape::String {
        return None;
    }
    let Ok(value) = ActionInput::normalized_text(value) else {
        return Some(TextInputEvaluation {
            normalized_value: String::new(),
            confirmed_value: String::new(),
            issue: None,
            can_confirm: false,
        });
    };
    let mut confirmed_value = value;
    let issue = match check_text_action(kind, value, platform) {
        Err(ActionRejection::Unsupported) => Some(TextInputIssue::UnsupportedPlatform),
        Err(ActionRejection::Invalid(_)) => Some(match descriptor.input_form {
            InputForm::Url => TextInputIssue::InvalidUrl,
            InputForm::KeyboardShortcut => TextInputIssue::InvalidKeyboardShortcut,
            _ => TextInputIssue::InvalidInput,
        }),
        Ok(()) => match descriptor.input_form {
            InputForm::Folder => {
                (lookup(value) == Some(false)).then_some(TextInputIssue::DirectoryUnavailable)
            }
            InputForm::Shortcut => {
                let mut names = shortcuts.peekable();
                if names.peek().is_some() && !names.clone().any(|name| name == value) {
                    let folded = value.to_lowercase();
                    let mut matches = names.filter(|name| name.to_lowercase() == folded);
                    match matches.next() {
                        None => Some(TextInputIssue::ShortcutNotFound),
                        Some(first) if matches.any(|name| name != first) => {
                            Some(TextInputIssue::AmbiguousShortcut)
                        }
                        Some(first) => {
                            confirmed_value = first;
                            None
                        }
                    }
                } else {
                    None
                }
            }
            _ => None,
        },
    };
    Some(TextInputEvaluation {
        normalized_value: value.to_owned(),
        confirmed_value: confirmed_value.to_owned(),
        issue,
        can_confirm: issue.is_none(),
    })
}
