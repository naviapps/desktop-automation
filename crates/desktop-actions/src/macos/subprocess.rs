//! Child processes for scripts, screen captures and the list of the user's shortcuts.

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

/// What a child process runs and what to read from it.
pub struct Request {
    executable: String,
    arguments: Vec<String>,
    capture: Capture,
    maximum_output_bytes: usize,
    timeout_nanoseconds: Option<u64>,
}

impl Request {
    /// Lists the names of the user's shortcuts. The result has them in
    /// [`Outcome::shortcut_names`].
    pub fn shortcuts(maximum_output_bytes: usize, timeout: Duration) -> Self {
        Self::list_shortcuts("/usr/bin/shortcuts", maximum_output_bytes, timeout)
    }

    fn list_shortcuts(executable: &str, maximum_output_bytes: usize, timeout: Duration) -> Self {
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

/// How a child ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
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

/// The result of a child. It has no other output of the child.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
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
    /// Performs a step with [`Dispatch::Subprocess`] and waits for its child. Use a worker thread.
    /// Then advance with [`AdvanceOutcome::Commit`].
    ///
    /// Another thread can cancel the child through `control`. Without one, the step fails.
    ///
    /// [`AdvanceOutcome::Commit`]: crate::macos::AdvanceOutcome::Commit
    /// [`Dispatch::Subprocess`]: crate::macos::Dispatch::Subprocess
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
