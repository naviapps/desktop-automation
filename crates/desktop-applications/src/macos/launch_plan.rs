//! How to find an application for the text that a user entered.

/// How to interpret a launch target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LaunchTargetKind {
    /// The target looks like a path but contains a NUL character.
    InvalidPath,
    /// The target is a path.
    ExplicitPath,
    /// The target is a name or bundle identifier to look up.
    Search,
}

/// A way to find an installed application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LaunchLookup {
    /// By registered bundle identifier.
    Registered,
    /// By file name in the application directories.
    Named,
}

/// How to find an application for a launch target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LaunchPlan {
    /// How to interpret the target.
    pub(super) kind: LaunchTargetKind,
    /// The lookups to try, in order. Empty for a path.
    pub(super) order: &'static [LaunchLookup],
    /// The file name for a lookup by name, with the `.app` extension.
    pub(super) bundle_file_name: Option<String>,
}

/// Select an explicit path or determine the order of installed lookups.
/// The adapter resolves the supplied spelling against OS paths and registrations.
pub(super) fn plan_launch(target: &str) -> LaunchPlan {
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

/// Return the first usable name in the order supplied by the native adapter.
pub(super) fn select_display_name<T: AsRef<str>>(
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

#[cfg(test)]
mod tests;
