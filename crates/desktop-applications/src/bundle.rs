//! Deterministic rules for macOS application bundle lookup and presentation.

use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LaunchTargetKind {
    InvalidPath,
    ExplicitPath,
    Search,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LaunchLookup {
    Registered,
    Named,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationLaunchPlan {
    pub kind: LaunchTargetKind,
    pub order: &'static [LaunchLookup],
    pub bundle_file_name: Option<String>,
}

/// Select an explicit path or determine the order of installed lookups.
/// The adapter resolves the supplied spelling against OS paths and registrations.
pub fn plan_application_launch(target: &str) -> ApplicationLaunchPlan {
    use LaunchLookup::{Named, Registered};

    let has_nul = target.as_bytes().contains(&0);
    if target.starts_with('~') || target.contains('/') {
        return ApplicationLaunchPlan {
            kind: if has_nul {
                LaunchTargetKind::InvalidPath
            } else {
                LaunchTargetKind::ExplicitPath
            },
            order: &[],
            bundle_file_name: None,
        };
    }

    let order: &[_] = if target.contains('.') {
        &[Registered, Named]
    } else {
        &[Named, Registered]
    };
    let bundle_file_name = (!target.is_empty() && !has_nul).then(|| {
        // Foundation does not recognize an extension after an empty, "." or ".." stem.
        let has_app_extension = target.rsplit_once('.').is_some_and(|(stem, extension)| {
            !matches!(stem, "" | "." | "..") && extension.eq_ignore_ascii_case("app")
        });
        if has_app_extension {
            target.to_owned()
        } else {
            format!("{target}.app")
        }
    });
    ApplicationLaunchPlan {
        kind: LaunchTargetKind::Search,
        order,
        bundle_file_name,
    }
}

/// Reasons a registered launch attempt may fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RegistrationFailure {
    #[serde(rename = "invalidApplicationBundleURL")]
    InvalidApplicationBundleUrl,
    InvalidBundleIdentifier,
    InstalledApplicationNotFound,
    ApplicationBundleNotFound,
    RequestRejected,
}

impl fmt::Display for RegistrationFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidApplicationBundleUrl => "Invalid application bundle URL",
            Self::InvalidBundleIdentifier => "Invalid application bundle identifier",
            Self::InstalledApplicationNotFound => "Installed application not found",
            Self::ApplicationBundleNotFound => "Application bundle not found",
            Self::RequestRejected => "Application opening request was rejected",
        })
    }
}

impl std::error::Error for RegistrationFailure {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistrationFallback {
    pub try_another_registration: bool,
    pub try_installed_name: bool,
}

impl RegistrationFailure {
    /// A stale installation permits another registration. Only an unresolved
    /// registration lookup permits switching to an installed name.
    pub fn fallback(self) -> RegistrationFallback {
        RegistrationFallback {
            try_another_registration: matches!(
                self,
                Self::InvalidApplicationBundleUrl | Self::ApplicationBundleNotFound
            ),
            try_installed_name: matches!(
                self,
                Self::InvalidBundleIdentifier | Self::InstalledApplicationNotFound
            ),
        }
    }
}

/// Return the first usable name in the order supplied by the native adapter.
pub fn select_display_name<T: AsRef<str>>(
    candidates: impl IntoIterator<Item = Option<T>>,
) -> Option<T> {
    // Foundation's whitespacesAndNewlines also includes ZERO WIDTH SPACE.
    candidates.into_iter().flatten().find(|candidate| {
        !candidate
            .as_ref()
            .chars()
            .all(|character| character.is_whitespace() || character == '\u{200b}')
    })
}
