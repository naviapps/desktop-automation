//! Blocking workers for macOS subprocess actions and Shortcuts discovery.

use crate::run::{ActionRun, DispatchError};
#[cfg(target_os = "macos")]
use std::path::Path;
#[cfg(target_os = "macos")]
use std::time::Duration;

#[cfg(target_os = "macos")]
mod native;

#[cfg(target_os = "macos")]
pub use native::Control;

/// A subprocess control is only available on macOS.
#[cfg(not(target_os = "macos"))]
pub struct Control {
    _unavailable: std::convert::Infallible,
}

#[cfg(target_os = "macos")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Capture {
    None,
    Shortcuts,
    AppleScriptError,
}

/// Selects a literal executable, its arguments and one bounded output capture.
#[cfg(target_os = "macos")]
pub struct Request {
    executable: String,
    arguments: Vec<String>,
    capture: Capture,
    maximum_output_bytes: usize,
    timeout_nanoseconds: Option<u64>,
}

#[cfg(target_os = "macos")]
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
    Exited,
    Signaled,
    Cancelled,
    TimedOut,
    OutputLimitExceeded,
    ExecutionFailed,
    Unavailable,
    InvalidOutput,
}

/// Process outcome with any captured data reduced to names or an error number.
#[derive(Debug, PartialEq, Eq)]
pub struct Outcome {
    pub status: Status,
    pub termination_status: Option<i32>,
    pub shortcut_names: Option<Vec<String>>,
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
        #[cfg(target_os = "macos")]
        {
            let result = native::action::perform_step(control, method);
            self.finish_native_step(id, result);
            Ok(())
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (method, control);
            unreachable!("claimed subprocess steps require macOS")
        }
    }
}
