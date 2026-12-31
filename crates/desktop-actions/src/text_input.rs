use crate::{
    ActionInput, ActionKind, InputForm, InputShape, Platform,
    plan::{ActionRejection, check_text_action},
};
use serde::{Deserialize, Serialize};

/// Why a draft cannot be confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TextInputIssue {
    /// The text cannot be used as this input.
    InvalidInput,
    /// The action is not available on the platform.
    UnsupportedPlatform,
    /// The text is not an absolute URL.
    InvalidUrl,
    /// The text is not a key combination that the platform supports.
    InvalidKeyboardShortcut,
    /// The folder does not exist or cannot be opened.
    DirectoryUnavailable,
    /// No shortcut has this name.
    ShortcutNotFound,
    /// Several shortcuts differ from this name only by case.
    AmbiguousShortcut,
}

/// Drafts remain caller-owned. These values are proposals for an explicit confirmation only.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextInputEvaluation {
    /// The draft without surrounding whitespace.
    pub normalized_value: String,
    /// The text to store if the user confirms. It can correct the case of a shortcut name.
    pub confirmed_value: String,
    /// The problem, if there is one.
    pub issue: Option<TextInputIssue>,
    /// Whether the draft can be confirmed.
    pub can_confirm: bool,
}

/// Evaluate borrowed draft text and observed Shortcut names for a text action.
/// Returns `None` for non-text input forms. Observations are provided by the caller.
/// An empty iterator leaves the Shortcut list unobserved. The directory lookup
/// runs at most once with the normalized path of a valid folder request.
/// Returning `None` from the lookup leaves directory availability unobserved.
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
