use std::fmt;

use desktop_applications::{ApplicationTarget, IdentifierKind, ProcessIdentity, ValidationError};
use objc2::{
    MainThreadMarker,
    rc::{Retained, autoreleasepool},
};
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};

use crate::{
    copy_string, current_running_application, running_application_for_process_identifier,
    start_time,
};

/// An AppKit request to send to a revalidated running application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplicationControl {
    /// The raw bits of `NSApplicationActivationOptions`.
    Activate(usize),
    Hide,
    Terminate,
    ForceTerminate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplicationControlError {
    InvalidProcessIdentifier,
    InvalidBundleIdentifier,
    ApplicationNotFound,
    ApplicationTerminated,
    ApplicationBundleIdentifierUnavailable,
    ApplicationBundleIdentifierMismatch,
    RequestRejected,
    ProcessIdentityUnavailable,
    ProcessIdentityMismatch,
}

impl fmt::Display for ApplicationControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidProcessIdentifier => "Invalid process ID",
            Self::InvalidBundleIdentifier => "Invalid application bundle identifier",
            Self::ApplicationNotFound => "Running application not found",
            Self::ApplicationTerminated => "Application has terminated",
            Self::ApplicationBundleIdentifierUnavailable => {
                "Application bundle identifier is unavailable"
            }
            Self::ApplicationBundleIdentifierMismatch => {
                "Application bundle identifier does not match"
            }
            Self::RequestRejected => "AppKit rejected the application control request",
            Self::ProcessIdentityUnavailable => "Process creation token is unavailable",
            Self::ProcessIdentityMismatch => "Application process identity changed",
        })
    }
}

impl std::error::Error for ApplicationControlError {}

impl From<ValidationError> for ApplicationControlError {
    fn from(error: ValidationError) -> Self {
        match error {
            ValidationError::InvalidProcessId => Self::InvalidProcessIdentifier,
            ValidationError::InvalidIdentifier => Self::InvalidBundleIdentifier,
            ValidationError::Terminated => Self::ApplicationTerminated,
            ValidationError::IdentityUnavailable => Self::ProcessIdentityUnavailable,
            ValidationError::TargetChanged | ValidationError::DuplicateProcess => {
                Self::ProcessIdentityMismatch
            }
            ValidationError::IdentifierUnavailable => Self::ApplicationBundleIdentifierUnavailable,
            ValidationError::IdentifierMismatch => Self::ApplicationBundleIdentifierMismatch,
        }
    }
}

/// Sends an activation request to the current application. Success means that
/// AppKit accepted the request.
pub fn activate_current_application(
    _main_thread: MainThreadMarker,
    options: usize,
) -> Result<(), ApplicationControlError> {
    autoreleasepool(|_| activate_current(Some(current_running_application()), options))
}

/// Resolves and revalidates `expected`, then requests an effect from that same
/// retained AppKit instance. Success means that AppKit accepted the request.
pub fn control_running_application(
    _main_thread: MainThreadMarker,
    expected: ApplicationTarget<'_>,
    request: ApplicationControl,
) -> Result<(), ApplicationControlError> {
    autoreleasepool(|_| {
        control_running(
            expected,
            request,
            running_application_for_process_identifier,
        )
    })
}

trait RunningApplication {
    fn process_identifier(&self) -> i32;
    fn is_terminated(&self) -> bool;
    fn start_time(&self) -> u64;
    fn bundle_identifier(&self) -> Option<String>;
    fn request(&self, request: ApplicationControl) -> bool;
}

impl RunningApplication for Retained<NSRunningApplication> {
    fn process_identifier(&self) -> i32 {
        self.processIdentifier()
    }

    fn is_terminated(&self) -> bool {
        self.isTerminated()
    }

    fn start_time(&self) -> u64 {
        start_time(self)
    }

    fn bundle_identifier(&self) -> Option<String> {
        self.bundleIdentifier().as_deref().map(copy_string)
    }

    fn request(&self, request: ApplicationControl) -> bool {
        match request {
            ApplicationControl::Activate(options) => {
                self.activateWithOptions(NSApplicationActivationOptions::from_bits_retain(options))
            }
            ApplicationControl::Hide => self.hide(),
            ApplicationControl::Terminate => self.terminate(),
            ApplicationControl::ForceTerminate => self.forceTerminate(),
        }
    }
}

fn live_application<T: RunningApplication>(
    candidate: Option<T>,
    expected_pid: Option<i32>,
) -> Result<T, ApplicationControlError> {
    let application = candidate.ok_or(ApplicationControlError::ApplicationNotFound)?;
    let pid = application.process_identifier();
    if expected_pid.is_some_and(|expected| pid != expected) {
        return Err(ApplicationControlError::ApplicationNotFound);
    }
    if pid <= 0 {
        return Err(ApplicationControlError::InvalidProcessIdentifier);
    }
    if application.is_terminated() {
        return Err(ApplicationControlError::ApplicationTerminated);
    }
    Ok(application)
}

fn activate_current(
    candidate: Option<impl RunningApplication>,
    options: usize,
) -> Result<(), ApplicationControlError> {
    let application = live_application(candidate, None)?;
    request_result(application.request(ApplicationControl::Activate(options)))
}

fn control_running<T: RunningApplication>(
    expected: ApplicationTarget<'_>,
    request: ApplicationControl,
    lookup: impl FnOnce(i32) -> Option<T>,
) -> Result<(), ApplicationControlError> {
    let pid = i32::try_from(expected.identity.process_id)
        .ok()
        .filter(|&pid| pid > 0)
        .ok_or(ApplicationControlError::InvalidProcessIdentifier)?;
    if expected.terminated {
        return Err(ApplicationControlError::ApplicationTerminated);
    }
    if let Some((IdentifierKind::Bundle, bundle_identifier)) = expected.identifier {
        IdentifierKind::Bundle.normalized_value(bundle_identifier)?;
    }

    let application = live_application(lookup(pid), Some(pid))?;
    let process_id = u32::try_from(application.process_identifier()).unwrap_or(0);
    let bundle_identifier = expected
        .identifier
        .and_then(|_| application.bundle_identifier());
    let terminated = application.is_terminated();
    expected.validate_against(ApplicationTarget {
        identity: ProcessIdentity {
            process_id,
            start_time: application.start_time(),
        },
        identifier: bundle_identifier
            .as_deref()
            .map(|value| (IdentifierKind::Bundle, value)),
        terminated,
    })?;
    request_result(application.request(request))
}

fn request_result(accepted: bool) -> Result<(), ApplicationControlError> {
    accepted
        .then_some(())
        .ok_or(ApplicationControlError::RequestRejected)
}

#[cfg(test)]
mod tests;
