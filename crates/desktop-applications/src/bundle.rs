//! Deterministic rules for macOS application bundle lookup and presentation.

use std::fmt;

use serde::{Deserialize, Serialize};

/// How to interpret a launch target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LaunchTargetKind {
    /// The target looks like a path but contains a NUL character.
    InvalidPath,
    /// The target is a path.
    ExplicitPath,
    /// The target is a name or bundle identifier to look up.
    Search,
}

/// A way to find an installed application.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LaunchLookup {
    /// By registered bundle identifier.
    Registered,
    /// By file name in the application directories.
    Named,
}

/// How to find an application for a launch target.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchPlan {
    /// How to interpret the target.
    pub kind: LaunchTargetKind,
    /// The lookups to try, in order. Empty for a path.
    pub order: &'static [LaunchLookup],
    /// The file name for a lookup by name, with the `.app` extension.
    pub bundle_file_name: Option<String>,
}

/// Select an explicit path or determine the order of installed lookups.
/// The adapter resolves the supplied spelling against OS paths and registrations.
pub fn plan_launch(target: &str) -> LaunchPlan {
    use LaunchLookup::{Named, Registered};

    let has_nul = target.as_bytes().contains(&0);
    if target.starts_with('~') || target.contains('/') {
        return LaunchPlan {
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
    LaunchPlan {
        kind: LaunchTargetKind::Search,
        order,
        bundle_file_name,
    }
}

/// Reasons a registered launch attempt may fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RegistrationFailure {
    /// The registered location is not an application bundle.
    #[serde(rename = "invalidApplicationBundleURL")]
    InvalidApplicationBundleUrl,
    /// The bundle identifier is empty or contains control characters.
    InvalidBundleIdentifier,
    /// No installed application is registered.
    InstalledApplicationNotFound,
    /// The registered bundle no longer exists.
    ApplicationBundleNotFound,
    /// The system rejected the request.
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

/// What to try after a registered application could not be opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistrationFallback {
    /// Try another registration of the same identifier.
    pub try_another_registration: bool,
    /// Look up the application by name.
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
