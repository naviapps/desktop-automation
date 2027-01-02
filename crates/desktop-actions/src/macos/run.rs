use crate::macos::failure;
use crate::{
    ActionExecution, ActionExecutionReport, ActionRequest, ActionResult, ErrorCode, ExecutionError,
    MacosPrerequisite, Method, Permission, Platform, Step,
};
use serde::Serialize;
use std::sync::Weak;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Performs the steps of one action and collects their results.
///
/// Start with [`AdvanceOutcome::Begin`]. For each step, prepare what it needs, perform it as its
/// [`Dispatch`] says and advance. The steps are alternatives, so the run ends at the first success.
/// To cancel an action, drop its run. Advancing it would try the next alternative.
pub struct ActionRun(Arc<Mutex<Run>>);

/// Which method performs a step, and on which thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dispatch {
    /// [`ActionRun::perform_step`] on any thread.
    Native,
    /// [`ActionRun::perform_step`] on the main thread.
    MainThread,
    /// [`ActionRun::perform_step`] on the main thread, for an editing key of the active layout.
    Editing,
    /// [`ActionRun::perform_subprocess`] on a worker thread.
    Subprocess,
    /// [`ActionRun::launch_application`] on the main thread.
    ApplicationLaunch,
}

/// Why a step was not performed. The step is still outstanding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DispatchError {
    /// The step is not the outstanding one, or another method performs it.
    InvalidStep,
    /// The step needs the main thread.
    NotMainThread,
    /// The check of the host refused the step.
    Cancelled,
}

impl std::fmt::Display for DispatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidStep => "the step is not outstanding or another method performs it",
            Self::NotMainThread => "the step needs the main thread",
            Self::Cancelled => "the host refused the step",
        })
    }
}
impl std::error::Error for DispatchError {}

/// How the outstanding step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdvanceOutcome {
    /// Start the run.
    Begin,
    /// A method performed the step. Its result counts, whether it succeeded or not.
    Commit,
    /// The user or the system denied a permission.
    Denied(Permission),
    /// System Events could not be started.
    SystemEventsUnavailable,
    /// The host could not perform the step.
    DispatchFailed,
}

/// The step to perform next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepInfo {
    /// The identifier to pass back when advancing.
    pub id: u64,
    /// The handler for the step.
    pub dispatch: Dispatch,
    /// What to prepare before the step, in order.
    pub prerequisites: [Option<MacosPrerequisite>; 3],
}

impl StepInfo {
    fn new(execution: &ActionExecution, id: u64, step: &Step, dispatch: Dispatch) -> Self {
        let mut prerequisites = [None; 3];
        for (index, prerequisite) in execution.macos_prerequisites(step).enumerate() {
            prerequisites[index] = Some(prerequisite);
        }
        Self {
            id,
            dispatch,
            prerequisites,
        }
    }
}

/// The result of a finished run.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[non_exhaustive]
#[serde(rename_all = "camelCase")]
pub struct RunOutcome {
    /// The result of the last attempt.
    pub final_result: ActionResult,
    /// Whether the host should tell the user that Automation was denied.
    pub notify_automation_denied: bool,
    /// The AppleScript error number of the denial.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automation_error_number: Option<i64>,
}

/// Every attempt of a finished run.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[non_exhaustive]
#[serde(rename_all = "camelCase")]
pub struct RunReport {
    /// Every attempt.
    pub outcome: ActionExecutionReport,
    /// Whether the host should tell the user that Automation was denied.
    pub notify_automation_denied: bool,
    /// The AppleScript error number of the denial.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automation_error_number: Option<i64>,
}

struct Run {
    execution: ActionExecution,
    pending: Option<PendingAttempt>,
}

struct PendingAttempt {
    started_at: Instant,
    prerequisites: [Option<MacosPrerequisite>; 3],
    native_step: NativeStep,
}

enum NativeStep {
    Ready(Method),
    Running,
    Finished(ActionResult),
}

impl PendingAttempt {
    fn failure(&self, outcome: AdvanceOutcome) -> Option<ActionResult> {
        use MacosPrerequisite::{
            Accessibility, Automation, ScreenRecording, StartSystemEvents, SyntheticKeyEvents,
        };

        let requires = |prerequisite| self.prerequisites.contains(&Some(prerequisite));
        let permission = match outcome {
            AdvanceOutcome::Denied(Permission::Accessibility)
                if requires(Accessibility) || requires(SyntheticKeyEvents) =>
            {
                Permission::Accessibility
            }
            AdvanceOutcome::Denied(Permission::Automation) if requires(Automation) => {
                Permission::Automation
            }
            AdvanceOutcome::Denied(Permission::ScreenRecording) if requires(ScreenRecording) => {
                Permission::ScreenRecording
            }
            AdvanceOutcome::SystemEventsUnavailable if requires(StartSystemEvents) => {
                return Some(failure(
                    ErrorCode::InternalError,
                    "System Events is not running.",
                    None,
                ));
            }
            AdvanceOutcome::DispatchFailed => {
                return Some(failure(
                    ErrorCode::InternalError,
                    "Native action dispatch failed.",
                    None,
                ));
            }
            _ => return None,
        };
        Some(failure(ErrorCode::PermissionDenied, "", Some(permission)))
    }
}

/// How to perform a method, or its result if there is nothing to perform.
fn dispatch(method: &Method) -> Result<Dispatch, ActionResult> {
    use Dispatch::{ApplicationLaunch, Editing, MainThread, Native, Subprocess};

    Ok(match method {
        Method::KeyEvent { .. } | Method::SystemKey { .. } => Native,
        Method::MacosEditingKey { .. } => Editing,
        Method::OpenUrl { .. }
        | Method::OpenFolder { .. }
        | Method::RunShortcut { .. }
        | Method::HideFrontmostApplication {}
        | Method::TerminateFrontmostApplication {}
        | Method::WindowPlacement { .. }
        | Method::WindowMove { .. }
        | Method::WindowClose {}
        | Method::WindowMinimize {}
        | Method::WindowToggleFullScreen {} => MainThread,
        Method::AppleScript { .. } | Method::ScreenCapture { .. } => Subprocess,
        Method::LaunchApplication { .. } => ApplicationLaunch,
        Method::InvalidInput { message } => {
            return Err(failure(ErrorCode::InvalidInput, message, None));
        }
        Method::KeyboardShortcut { .. }
        | Method::WindowsPhysicalKey { .. }
        | Method::LockSession {}
        | Method::ToggleDesktop {} => {
            unreachable!("a macOS plan resolves shortcuts and has no Windows methods")
        }
    })
}

impl Dispatch {
    fn check_thread(self, on_main_thread: bool) -> Result<(), DispatchError> {
        match self {
            Self::MainThread | Self::Editing | Self::ApplicationLaunch if !on_main_thread => {
                Err(DispatchError::NotMainThread)
            }
            _ => Ok(()),
        }
    }
}

impl Run {
    fn advance(
        &mut self,
        id: u64,
        outcome: AdvanceOutcome,
    ) -> Result<Option<StepInfo>, ExecutionError> {
        match (&self.pending, outcome) {
            (None, AdvanceOutcome::Begin) if id == 0 && self.execution.report_ref().is_err() => {}
            (
                Some(PendingAttempt {
                    started_at,
                    native_step: NativeStep::Finished(result),
                    ..
                }),
                AdvanceOutcome::Commit,
            ) => {
                let duration = Some(started_at.elapsed().as_secs_f64());
                self.execution.record(id, result.clone(), duration)?;
            }
            (Some(attempt), outcome) if matches!(attempt.native_step, NativeStep::Ready(_)) => {
                let result = attempt
                    .failure(outcome)
                    .ok_or(ExecutionError::InvalidStep)?;
                let duration = Some(attempt.started_at.elapsed().as_secs_f64());
                self.execution.record(id, result, duration)?;
            }
            _ => return Err(ExecutionError::InvalidStep),
        }

        self.pending = None;
        while let Some((id, step)) = self.execution.next_step()? {
            let dispatch = match dispatch(&step.method) {
                Ok(dispatch) => dispatch,
                Err(result) => {
                    self.execution.record(id, result, None)?;
                    continue;
                }
            };
            let info = StepInfo::new(&self.execution, id, &step, dispatch);
            self.pending = Some(PendingAttempt {
                started_at: Instant::now(),
                prerequisites: info.prerequisites,
                native_step: NativeStep::Ready(step.method),
            });
            return Ok(Some(info));
        }
        Ok(None)
    }
}

pub(crate) struct NativeStepCompletion {
    run: Weak<Mutex<Run>>,
    id: u64,
}

impl NativeStepCompletion {
    pub(crate) fn finish(&self, result: ActionResult) -> bool {
        self.run
            .upgrade()
            .is_some_and(|run| finish_native_step(&run, self.id, result))
    }
}

impl ActionRun {
    /// Plans an action for macOS.
    pub fn for_action(action: &ActionRequest) -> Self {
        Self::new(ActionExecution::for_action(action, Platform::Macos))
    }

    /// Creates a run of your own steps. See [`Plan::from_steps`](crate::Plan::from_steps).
    pub fn from_steps(steps: Vec<Step>) -> Self {
        Self::new(ActionExecution::from_steps(steps, Platform::Macos))
    }

    fn new(execution: ActionExecution) -> Self {
        Self(Arc::new(Mutex::new(Run {
            execution,
            pending: None,
        })))
    }

    /// Ends the outstanding step and returns the next one, or `None` at the end of the run.
    ///
    /// Start with the identifier 0 and [`AdvanceOutcome::Begin`]. After an error, the step is still
    /// outstanding.
    pub fn advance(
        &self,
        id: u64,
        outcome: AdvanceOutcome,
    ) -> Result<Option<StepInfo>, ExecutionError> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .advance(id, outcome)
    }

    /// The result of the finished run, without its earlier attempts.
    pub fn outcome(&self) -> Result<RunOutcome, ExecutionError> {
        let run = self.0.lock().unwrap_or_else(|error| error.into_inner());
        let report = run.execution.report_ref()?;
        let denial = run.execution.automation_denial()?;
        Ok(RunOutcome {
            final_result: report.final_result().clone(),
            notify_automation_denied: denial.is_some(),
            automation_error_number: denial.flatten(),
        })
    }

    /// Every attempt of the finished run.
    pub fn report(&self) -> Result<RunReport, ExecutionError> {
        let run = self.0.lock().unwrap_or_else(|error| error.into_inner());
        let outcome = run.execution.report_ref()?;
        let denial = run.execution.automation_denial()?;
        Ok(RunReport {
            outcome: outcome.clone(),
            notify_automation_denied: denial.is_some(),
            automation_error_number: denial.flatten(),
        })
    }

    pub(crate) fn take_native_step(
        &self,
        id: u64,
        on_main_thread: bool,
    ) -> Result<Method, DispatchError> {
        use Dispatch::{Editing, MainThread, Native};

        self.claim_native_step(id, &[Native, MainThread, Editing], on_main_thread)
    }

    pub(crate) fn take_subprocess_step(&self, id: u64) -> Result<Method, DispatchError> {
        self.claim_native_step(id, &[Dispatch::Subprocess], false)
    }

    pub(crate) fn take_application_launch(
        &self,
        id: u64,
        on_main_thread: bool,
    ) -> Result<Method, DispatchError> {
        self.claim_native_step(id, &[Dispatch::ApplicationLaunch], on_main_thread)
    }

    pub(crate) fn restore_application_launch(&self, id: u64, value: String) {
        let mut run = self.0.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(run.execution.pending_step_id(), Some(id));
        let attempt = run.pending.as_mut().expect("outstanding launch");
        assert!(matches!(attempt.native_step, NativeStep::Running));
        attempt.native_step = NativeStep::Ready(Method::LaunchApplication { value });
    }

    pub(crate) fn native_completion(&self, id: u64) -> NativeStepCompletion {
        NativeStepCompletion {
            run: Arc::downgrade(&self.0),
            id,
        }
    }

    fn claim_native_step(
        &self,
        id: u64,
        handled: &[Dispatch],
        on_main_thread: bool,
    ) -> Result<Method, DispatchError> {
        let mut run = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if run.execution.pending_step_id() != Some(id) {
            return Err(DispatchError::InvalidStep);
        }
        let Some(attempt) = run.pending.as_mut() else {
            return Err(DispatchError::InvalidStep);
        };
        let NativeStep::Ready(method) = &attempt.native_step else {
            return Err(DispatchError::InvalidStep);
        };
        match dispatch(method) {
            Ok(dispatch) if handled.contains(&dispatch) => dispatch.check_thread(on_main_thread)?,
            _ => return Err(DispatchError::InvalidStep),
        }
        let NativeStep::Ready(method) =
            std::mem::replace(&mut attempt.native_step, NativeStep::Running)
        else {
            unreachable!("checked outstanding native method");
        };
        Ok(method)
    }

    pub(crate) fn finish_native_step(&self, id: u64, result: ActionResult) {
        assert!(finish_native_step(&self.0, id, result));
    }
}

fn finish_native_step(run: &Mutex<Run>, id: u64, result: ActionResult) -> bool {
    let mut run = run.lock().unwrap_or_else(|e| e.into_inner());
    if run.execution.pending_step_id() != Some(id) {
        return false;
    }
    let Some(attempt) = run.pending.as_mut() else {
        return false;
    };
    if !matches!(attempt.native_step, NativeStep::Running) {
        return false;
    }
    attempt.native_step = NativeStep::Finished(result);
    true
}
