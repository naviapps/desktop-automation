//! Blocking workers for macOS subprocess actions and Shortcuts discovery.

use crate::macos::run::{ActionRun, DispatchError};
use std::path::Path;
use std::time::Duration;

mod native;

pub use native::Control;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Capture {
    None,
    Shortcuts,
    AppleScriptError,
}

/// Selects a literal executable, its arguments and one bounded output capture.
pub struct Request {
    executable: String,
    arguments: Vec<String>,
    capture: Capture,
    maximum_output_bytes: usize,
    timeout_nanoseconds: Option<u64>,
}

impl Request {
    /// Requests the fixed Shortcuts `list` command with bounded output and time.
    pub fn shortcuts(
        executable: impl Into<String>,
        maximum_output_bytes: usize,
        timeout: Duration,
    ) -> Self {
        Self {
            executable: executable.into(),
            arguments: Vec::new(),
            capture: Capture::Shortcuts,
            maximum_output_bytes,
            timeout_nanoseconds: Some(u64::try_from(timeout.as_nanos()).unwrap_or(u64::MAX)),
        }
    }

    fn valid(&self) -> bool {
        Path::new(&self.executable).is_absolute()
            && !self.executable.contains('\0')
            && self
                .arguments
                .iter()
                .all(|argument| !argument.contains('\0'))
            && (self.capture != Capture::Shortcuts || self.arguments.is_empty())
            && (self.capture == Capture::None) == (self.maximum_output_bytes == 0)
    }
}

/// How the child or its capture ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The child exited.
    Exited,
    /// A signal ended the child.
    Signaled,
    /// The host cancelled the child.
    Cancelled,
    /// The child exceeded its time limit.
    TimedOut,
    /// The child exceeded its output limit.
    OutputLimitExceeded,
    /// The child ran, but its result could not be collected.
    ExecutionFailed,
    /// The child could not be started.
    Unavailable,
    /// The output was not in the expected form.
    InvalidOutput,
}

/// Process outcome with any captured data reduced to names or an error number.
#[derive(Debug, PartialEq, Eq)]
pub struct Outcome {
    /// How the child ended.
    pub status: Status,
    /// The exit code or signal number.
    pub termination_status: Option<i32>,
    /// The shortcut names, for a [`Request::shortcuts`] request.
    pub shortcut_names: Option<Vec<String>>,
    /// The AppleScript error number, if the script reported one.
    pub error_number: Option<i64>,
}

impl From<Status> for Outcome {
    fn from(status: Status) -> Self {
        Self {
            status,
            termination_status: None,
            shortcut_names: None,
            error_number: None,
        }
    }
}

impl ActionRun {
    /// Performs and stages the outstanding AppleScript or screen capture step.
    ///
    /// Call on a blocking worker after host approval and permission checks.
    /// The control may be cancelled concurrently. With no control, the step
    /// stages a launch failure. A cancelled caller may abandon the staged result.
    pub fn perform_subprocess(
        &self,
        id: u64,
        control: Option<&Control>,
    ) -> Result<(), DispatchError> {
        let method = self.take_subprocess_step(id)?;
        self.finish_native_step(id, native::action::perform_step(control, method));
        Ok(())
    }
}
