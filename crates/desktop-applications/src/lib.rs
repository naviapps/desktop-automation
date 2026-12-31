#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![warn(missing_docs)]

mod bundle;
#[cfg(feature = "native")]
mod executable;
#[cfg(all(feature = "native", target_os = "macos"))]
pub mod macos;
mod resources;
#[cfg(all(feature = "native", windows))]
pub mod windows;
#[cfg(all(feature = "native", test, not(windows)))]
mod windows;
pub use bundle::*;
#[cfg(feature = "native")]
pub use executable::{ExecutablePathError, normalize_executable_path, same_executable_path_key};
pub use resources::*;

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, btree_map::Entry};
use std::fmt;

/// Identifiers are opaque OS lookup keys, not portable cross-machine identities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IdentifierKind {
    /// A macOS bundle identifier.
    Bundle,
    /// The path of a Windows executable.
    Executable,
    /// A Windows AppUserModelID.
    AppUserModel,
}

impl IdentifierKind {
    /// Validates the original UTF-8 and borrows the normalized spelling.
    pub fn normalized_value(self, value: &str) -> Result<&str, ValidationError> {
        let value = match self {
            Self::Bundle => value.trim(),
            _ => value,
        };
        if value.is_empty() || value.chars().any(char::is_control) {
            return Err(ValidationError::InvalidIdentifier);
        }
        Ok(value)
    }
}

/// An identifier with its kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplicationIdentifier {
    /// What the value identifies.
    pub kind: IdentifierKind,
    /// The identifier as the system reported it.
    pub value: String,
}

impl ApplicationIdentifier {
    /// Bundle lookup accepts surrounding Unicode whitespace. Paths and Windows
    /// lookup keys retain their exact spelling. No identifier is case folded.
    pub fn normalized(&self) -> Result<Self, ValidationError> {
        Ok(Self {
            kind: self.kind,
            value: self.normalized_value()?.into(),
        })
    }

    /// Validate an owned identifier, reusing the string if its spelling is unchanged.
    pub fn into_normalized(mut self) -> Result<Self, ValidationError> {
        let value = self.normalized_value()?;
        if value.len() != self.value.len() {
            self.value = value.into();
        }
        Ok(self)
    }

    fn normalized_value(&self) -> Result<&str, ValidationError> {
        self.kind.normalized_value(&self.value)
    }

    fn parts(&self) -> (IdentifierKind, &str) {
        (self.kind, &self.value)
    }
}

/// Start time is an opaque, nonzero platform-native process creation token.
/// It is compared only on the same machine and platform, never across OSes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProcessIdentity {
    /// The process ID.
    pub process_id: u32,
    /// When the process started, in a unit of the platform.
    pub start_time: u64,
}

impl ProcessIdentity {
    /// Returns the identity if both parts are known.
    pub fn validate(self) -> Result<Self, ValidationError> {
        if self.process_id == 0 {
            Err(ValidationError::InvalidProcessId)
        } else if self.start_time == 0 {
            Err(ValidationError::IdentityUnavailable)
        } else {
            Ok(self)
        }
    }
}

/// What was recorded about a running application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplicationSnapshot {
    /// The process.
    pub identity: ProcessIdentity,
    /// The application's identifier, if the system reported one.
    pub identifier: Option<ApplicationIdentifier>,
    /// The localized name, if the system reported one.
    pub display_name: Option<String>,
    /// Whether the application had already quit.
    pub terminated: bool,
}

/// Why a snapshot or target cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ValidationError {
    /// An identifier is empty or contains control characters.
    InvalidIdentifier,
    /// The process ID is zero.
    InvalidProcessId,
    /// The start time of the process is unknown.
    IdentityUnavailable,
    /// The process ID now belongs to another process.
    TargetChanged,
    /// The running application has no identifier to compare.
    IdentifierUnavailable,
    /// The running application has another identifier.
    IdentifierMismatch,
    /// The application has quit.
    Terminated,
    /// A sample lists the same process ID twice.
    DuplicateProcess,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidIdentifier => "Invalid application identifier",
            Self::InvalidProcessId => "Invalid process ID",
            Self::IdentityUnavailable => "Process creation token is unavailable",
            Self::TargetChanged => "Application process identity changed",
            Self::IdentifierUnavailable => "Application identifier is unavailable",
            Self::IdentifierMismatch => "Application identifier does not match",
            Self::Terminated => "Application has terminated",
            Self::DuplicateProcess => "Application sample contains a duplicate process ID",
        })
    }
}

impl std::error::Error for ValidationError {}

/// The metadata required to recheck a recorded application before an effect.
#[derive(Debug, Clone, Copy)]
pub struct ApplicationTarget<'a> {
    /// The process that was recorded.
    pub identity: ProcessIdentity,
    /// The identifier that was recorded.
    pub identifier: Option<(IdentifierKind, &'a str)>,
    /// Whether the application had already quit.
    pub terminated: bool,
}

impl<'a> From<&'a ApplicationSnapshot> for ApplicationTarget<'a> {
    fn from(snapshot: &'a ApplicationSnapshot) -> Self {
        Self {
            identity: snapshot.identity,
            identifier: snapshot
                .identifier
                .as_ref()
                .map(ApplicationIdentifier::parts),
            terminated: snapshot.terminated,
        }
    }
}

impl ApplicationTarget<'_> {
    /// Rechecks identity using the same policy as the owned snapshot API.
    pub fn validate_against(self, actual: Self) -> Result<(), ValidationError> {
        if self.identity.process_id == 0 || actual.identity.process_id == 0 {
            return Err(ValidationError::InvalidProcessId);
        }
        if self.terminated || actual.terminated {
            return Err(ValidationError::Terminated);
        }
        self.identity.validate()?;
        actual.identity.validate()?;
        if self.identity != actual.identity {
            return Err(ValidationError::TargetChanged);
        }
        if let Some((kind, value)) = self.identifier {
            let expected = kind.normalized_value(value)?;
            let (actual_kind, actual_value) = actual
                .identifier
                .ok_or(ValidationError::IdentifierUnavailable)?;
            let actual = actual_kind.normalized_value(actual_value)?;
            if kind != actual_kind || expected != actual {
                return Err(ValidationError::IdentifierMismatch);
            }
        }
        Ok(())
    }
}

/// Rechecks recorded identity before an OS adapter requests an effect. Adapters
/// must also retain/revalidate their native resource; this check is not atomic
/// with an OS operation and does not turn a PID into a durable process handle.
pub fn validate_target(
    expected: &ApplicationSnapshot,
    actual: &ApplicationSnapshot,
) -> Result<(), ValidationError> {
    ApplicationTarget::from(expected).validate_against(actual.into())
}

/// A change in the life of an application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Lifecycle {
    /// The application started.
    Launched,
    /// The application quit.
    Terminated,
    /// The application became frontmost.
    Activated,
    /// Another application became frontmost.
    Deactivated,
}

/// A change to one application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplicationEvent {
    /// What changed.
    pub lifecycle: Lifecycle,
    /// The application.
    pub application: ApplicationSnapshot,
}

/// Selects lifecycle events using an optional identifier in its OS namespace.
/// This also matches termination events, whose process may already be gone.
pub struct EventSelector {
    lifecycles: u8,
    identifier: Option<ApplicationIdentifier>,
}

impl EventSelector {
    /// Selects the given changes, and only one application if `identifier` is set.
    pub fn new(
        lifecycles: &[Lifecycle],
        identifier: Option<&ApplicationIdentifier>,
    ) -> Result<Self, ValidationError> {
        Ok(Self {
            lifecycles: lifecycles
                .iter()
                .fold(0, |mask, &lifecycle| mask | (1 << lifecycle as u8)),
            identifier: identifier
                .map(ApplicationIdentifier::normalized)
                .transpose()?,
        })
    }

    /// Whether an event is selected.
    pub fn matches(
        &self,
        lifecycle: Lifecycle,
        identifier: Option<&ApplicationIdentifier>,
    ) -> bool {
        self.includes_lifecycle(lifecycle)
            && self
                .identifier
                .as_ref()
                .is_none_or(|expected| Some(expected) == identifier)
    }

    fn includes_lifecycle(&self, lifecycle: Lifecycle) -> bool {
        self.lifecycles & (1 << lifecycle as u8) != 0
    }
}

/// A polling adapter supplies complete snapshots; the core derives transitions.
/// This deliberately contains no regular-app, exclusion or product profile policy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplicationState {
    /// The running applications, each process once.
    pub applications: Vec<ApplicationSnapshot>,
    /// The frontmost application. It must be one of `applications`.
    pub frontmost: Option<ProcessIdentity>,
}

struct IndexedState<'a> {
    applications: BTreeMap<u32, Cow<'a, ApplicationSnapshot>>,
    frontmost: Option<ProcessIdentity>,
}

impl<'a> IndexedState<'a> {
    fn new(
        sample: impl IntoIterator<Item = Cow<'a, ApplicationSnapshot>>,
        frontmost: Option<ProcessIdentity>,
    ) -> Result<Self, ValidationError> {
        let mut applications = BTreeMap::new();
        for mut application in sample {
            application.identity.validate()?;
            if application.terminated {
                return Err(ValidationError::Terminated);
            }
            let Entry::Vacant(entry) = applications.entry(application.identity.process_id) else {
                return Err(ValidationError::DuplicateProcess);
            };
            if let Some(identifier) = &application.identifier {
                let value = identifier.normalized_value()?;
                if value.len() != identifier.value.len() {
                    let normalized = ApplicationIdentifier {
                        kind: identifier.kind,
                        value: value.into(),
                    };
                    application.to_mut().identifier = Some(normalized);
                }
            }
            entry.insert(application);
        }
        let state = Self {
            applications,
            frontmost,
        };
        if let Some(identity) = frontmost {
            identity.validate()?;
            if !state.contains_process(identity) {
                return Err(ValidationError::TargetChanged);
            }
        }
        Ok(state)
    }

    fn contains_process(&self, identity: ProcessIdentity) -> bool {
        self.applications
            .get(&identity.process_id)
            .is_some_and(|app| app.identity == identity)
    }
}

impl TryFrom<ApplicationState> for IndexedState<'static> {
    type Error = ValidationError;

    fn try_from(state: ApplicationState) -> Result<Self, Self::Error> {
        Self::new(
            state.applications.into_iter().map(Cow::Owned),
            state.frontmost,
        )
    }
}

impl ApplicationState {
    /// Events use process identity rather than PID, so a PID reused between
    /// samples produces termination and launch rather than a silent replacement.
    pub fn reconcile(&self, next: &Self) -> Result<(Self, Vec<ApplicationEvent>), ValidationError> {
        self.reconcile_selected(next, None)
    }

    /// Reconcile both complete samples and return only the selected events.
    /// Sample validation precedes validation of the optional event selection.
    pub fn reconcile_selected(
        &self,
        next: &Self,
        selection: Option<(&[Lifecycle], Option<&ApplicationIdentifier>)>,
    ) -> Result<(Self, Vec<ApplicationEvent>), ValidationError> {
        let previous =
            IndexedState::new(self.applications.iter().map(Cow::Borrowed), self.frontmost)?;
        let current =
            IndexedState::new(next.applications.iter().map(Cow::Borrowed), next.frontmost)?;
        let selector = selection
            .map(|(lifecycles, identifier)| EventSelector::new(lifecycles, identifier))
            .transpose()?;
        let events = lifecycle_events(&previous, &current, selector.as_ref());
        Ok((
            Self {
                applications: current
                    .applications
                    .into_values()
                    .map(Cow::into_owned)
                    .collect(),
                frontmost: current.frontmost,
            },
            events,
        ))
    }
}

/// Retains one baseline and selector for a polling observer. Construction emits
/// no events. An invalid initial baseline is reported on advance, and a rejected
/// sample leaves the baseline intact.
pub struct ApplicationObservation {
    baseline: Result<IndexedState<'static>, ValidationError>,
    selector: Option<EventSelector>,
}

impl ApplicationObservation {
    /// Starts from `baseline` and reports the changes that `selector` selects.
    pub fn new(baseline: ApplicationState, selector: Option<EventSelector>) -> Self {
        Self {
            baseline: IndexedState::try_from(baseline),
            selector,
        }
    }

    /// Compares a new sample with the previous one and returns the changes.
    pub fn advance(
        &mut self,
        current: ApplicationState,
    ) -> Result<Vec<ApplicationEvent>, ValidationError> {
        let previous = self.baseline.as_ref().map_err(|error| *error)?;
        let current = IndexedState::try_from(current)?;
        let events = lifecycle_events(previous, &current, self.selector.as_ref());
        self.baseline = Ok(current);
        Ok(events)
    }
}

fn lifecycle_events(
    previous: &IndexedState<'_>,
    current: &IndexedState<'_>,
    selector: Option<&EventSelector>,
) -> Vec<ApplicationEvent> {
    let mut events = Vec::new();
    let mut record = |app: &ApplicationSnapshot, lifecycle| {
        if selector.is_none_or(|filter| filter.matches(lifecycle, app.identifier.as_ref())) {
            events.push(ApplicationEvent {
                lifecycle,
                application: ApplicationSnapshot {
                    terminated: lifecycle == Lifecycle::Terminated,
                    ..app.clone()
                },
            });
        }
    };
    let focus_changed = previous.frontmost != current.frontmost;
    if focus_changed && let Some(identity) = previous.frontmost {
        record(
            &previous.applications[&identity.process_id],
            Lifecycle::Deactivated,
        );
    }
    for (sample, other, lifecycle) in [
        (previous, current, Lifecycle::Terminated),
        (current, previous, Lifecycle::Launched),
    ] {
        if selector.is_some_and(|filter| !filter.includes_lifecycle(lifecycle)) {
            continue;
        }
        for app in sample.applications.values() {
            if !other.contains_process(app.identity) {
                record(app, lifecycle);
            }
        }
    }
    if focus_changed && let Some(identity) = current.frontmost {
        record(
            &current.applications[&identity.process_id],
            Lifecycle::Activated,
        );
    }
    events
}
