use crate::macos::failure;
use crate::{
    ActionExecution, ActionExecutionReport, ActionRequest, ActionResult, ErrorCode, ExecutionError,
    MacosPrerequisite, Method, Permission, Platform, Step,
};
use serde::Serialize;
use std::sync::Weak;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Owns ordered effects and their results for one run. No effects or callbacks run under its lock.
pub struct ActionRun(Arc<Mutex<Run>>);

/// Selects the host or native handler for a claimed instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dispatch {
    /// No handler in this crate, as for invalid input. The host resolves the step.
    Host,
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

/// Rejects a native operation without consuming its outstanding instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchError {
    /// The step is not the outstanding one or has another handler.
    InvalidStep,
    /// The handler cannot run now, for the given reason.
    Unavailable(&'static str),
    /// The host cancelled the step.
    Cancelled,
}

/// How the host resolved the current managed step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdvanceOutcome {
    /// Start the run.
    Begin,
    /// Record the staged result of the step.
    Commit,
    /// The user or the system denied a permission.
    Denied(Permission),
    /// System Events could not be started.
    SystemEventsUnavailable,
    /// The host could not perform the step.
    DispatchFailed,
}

/// The handler and ordered prerequisites for an outstanding step.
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

/// The final result and Automation notification metadata for a completed run.
#[derive(Debug, Serialize)]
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

/// The completed report and Automation notification metadata.
#[derive(Debug, Serialize)]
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

fn host_outcome(method: &Method) -> ActionResult {
    match method {
        Method::InvalidInput { message } => failure(ErrorCode::InvalidInput, message, None),
        Method::WindowsPhysicalKey { .. } | Method::LockSession {} | Method::ToggleDesktop {} => {
            failure(
                ErrorCode::UnsupportedAction,
                "This instruction requires Windows.",
                None,
            )
        }
        _ => failure(
            ErrorCode::InternalError,
            "Unexpected host action instruction.",
            None,
        ),
    }
}

struct MacosRoute {
    dispatch: Dispatch,
    requires_check: bool,
    main_thread_error: Option<&'static str>,
}

impl MacosRoute {
    fn for_method(method: &Method) -> Self {
        use Dispatch::{ApplicationLaunch, Editing, Host, MainThread, Native, Subprocess};

        let (dispatch, requires_check, main_thread_error) = match method {
            Method::KeyEvent { .. } | Method::SystemKey { .. } => (Native, true, None),
            Method::MacosEditingKey { .. } => (
                Editing,
                true,
                Some("Native editing shortcut requires the main thread"),
            ),
            Method::OpenUrl { .. } | Method::OpenFolder { .. } | Method::RunShortcut { .. } => (
                MainThread,
                true,
                Some("native workspace operation requires the main thread"),
            ),
            Method::HideFrontmostApplication {} | Method::TerminateFrontmostApplication {} => (
                MainThread,
                true,
                Some("native application control requires the main thread"),
            ),
            Method::WindowPlacement { .. } | Method::WindowMove { .. } => (
                MainThread,
                false,
                Some("native window placement requires the main thread"),
            ),
            Method::WindowClose {}
            | Method::WindowMinimize {}
            | Method::WindowToggleFullScreen {} => (
                MainThread,
                false,
                Some("native window operation requires the main thread"),
            ),
            Method::AppleScript { .. } | Method::ScreenCapture { .. } => (Subprocess, false, None),
            Method::LaunchApplication { .. } => (
                ApplicationLaunch,
                false,
                Some("native application launch requires the main thread"),
            ),
            Method::InvalidInput { .. }
            | Method::WindowsPhysicalKey { .. }
            | Method::KeyboardShortcut { .. }
            | Method::LockSession {}
            | Method::ToggleDesktop {} => (Host, false, None),
        };
        Self {
            dispatch,
            requires_check,
            main_thread_error,
        }
    }

    fn validate_thread(&self, on_main_thread: Option<bool>) -> Result<(), DispatchError> {
        match (on_main_thread, self.main_thread_error) {
            (None, _) => Err(DispatchError::Unavailable(
                "This instruction requires macOS.",
            )),
            (Some(false), Some(message)) => Err(DispatchError::Unavailable(message)),
            (Some(_), _) => Ok(()),
        }
    }
}

impl Run {
    fn advance(
        &mut self,
        id: u64,
        outcome: AdvanceOutcome,
    ) -> Result<Option<StepInfo>, ExecutionError> {
        if self.execution.platform() != Platform::Macos {
            return Err(ExecutionError::InvalidStep);
        }
        match (&self.pending, outcome) {
            (None, AdvanceOutcome::Begin) if id == 0 && self.execution.report_ref().is_err() => {}
            (Some(attempt), AdvanceOutcome::Commit)
                if matches!(attempt.native_step, NativeStep::Finished(_)) =>
            {
                let duration = Some(attempt.started_at.elapsed().as_secs_f64());
                self.execution.record_with(id, duration, || {
                    let Some(PendingAttempt {
                        native_step: NativeStep::Finished(result),
                        ..
                    }) = self.pending.take()
                    else {
                        unreachable!("checked native outcome");
                    };
                    result
                })?;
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

        let Some((id, step)) = self.execution.next_step()? else {
            self.pending = None;
            return Ok(None);
        };
        let dispatch = MacosRoute::for_method(&step.method).dispatch;
        let info = StepInfo::new(&self.execution, id, &step, dispatch);
        let native_step = if dispatch == Dispatch::Host {
            NativeStep::Finished(host_outcome(&step.method))
        } else {
            NativeStep::Ready(step.method)
        };
        self.pending = Some(PendingAttempt {
            started_at: Instant::now(),
            prerequisites: info.prerequisites,
            native_step,
        });
        Ok(Some(info))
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
    /// Plans an already validated action.
    pub fn for_action(action: &ActionRequest, platform: Platform) -> Self {
        Self::new(ActionExecution::for_action(action, platform))
    }

    /// Plans a raw action. Invalid input becomes a reportable host instruction with no effect.
    pub fn from_draft(bytes: &[u8], platform: Platform) -> Self {
        match ActionRequest::decode(bytes) {
            Ok(action) => Self::for_action(&action, platform),
            Err(error) => Self::from_steps(
                vec![Step {
                    method: Method::InvalidInput {
                        message: error.message,
                    },
                    is_fallback: false,
                }],
                platform,
            ),
        }
    }

    /// Normalizes caller-supplied instructions before running them.
    pub fn from_steps(steps: Vec<Step>, platform: Platform) -> Self {
        Self::new(ActionExecution::from_steps(steps, platform))
    }

    fn new(execution: ActionExecution) -> Self {
        Self(Arc::new(Mutex::new(Run {
            execution,
            pending: None,
        })))
    }

    /// Target adapter selected when constructing this run.
    pub fn platform(&self) -> Platform {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .execution
            .platform()
    }

    /// Starts a managed macOS run with ID zero and Begin, or resolves and advances a pending step.
    /// Ok(None) marks completion. Failed advances leave the outstanding instruction available.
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

    /// Returns the committed final result without copying the attempt history.
    /// Returns [`ExecutionError::NotFinished`] until the run completes.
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

    /// Returns the completed report without invoking any host callback.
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
        on_main_thread: Option<bool>,
        has_check: bool,
    ) -> Result<Method, DispatchError> {
        self.claim_native_step(id, |method| {
            use Dispatch::{Editing, MainThread, Native};

            let route = MacosRoute::for_method(method);
            if !matches!(route.dispatch, Native | MainThread | Editing)
                || (route.requires_check && !has_check)
            {
                return Err(DispatchError::InvalidStep);
            }
            route.validate_thread(on_main_thread)
        })
    }

    pub(crate) fn take_subprocess_step(&self, id: u64) -> Result<Method, DispatchError> {
        self.claim_native_step(id, |method| {
            if MacosRoute::for_method(method).dispatch != Dispatch::Subprocess {
                return Err(DispatchError::InvalidStep);
            }
            if !cfg!(target_os = "macos") {
                return Err(DispatchError::Unavailable(
                    "This instruction requires macOS.",
                ));
            }
            Ok(())
        })
    }

    pub(crate) fn take_application_launch(
        &self,
        id: u64,
        on_main_thread: Option<bool>,
    ) -> Result<Method, DispatchError> {
        self.claim_native_step(id, |method| {
            let route = MacosRoute::for_method(method);
            if route.dispatch != Dispatch::ApplicationLaunch {
                return Err(DispatchError::InvalidStep);
            }
            route.validate_thread(on_main_thread)
        })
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
        validate: impl FnOnce(&Method) -> Result<(), DispatchError>,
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
        validate(method)?;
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
