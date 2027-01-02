use crate::serde_object::present;
use crate::{ActionRequest, CodecError, Method, Permission, PermissionHint, Plan, Platform, Step};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use std::collections::BTreeSet;

const APPLE_EVENT_NOT_PERMITTED: i64 = -1743;
const APPLE_SCRIPT_ERROR_NUMBER: &str = "AppleScript error number";

/// The category of a failed action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
#[serde(rename_all = "kebab-case")]
pub enum ErrorCode {
    /// The input is invalid.
    InvalidInput,
    /// A macOS permission is missing.
    PermissionDenied,
    /// The target was not found.
    NotFound,
    /// Another window or application has taken the place of the target.
    TargetChanged,
    /// The target could not be opened.
    OpenFailed,
    /// A script failed.
    AppleScriptFailed,
    /// The screen could not be captured.
    ScreenCaptureFailed,
    /// The adapter or host failed.
    InternalError,
    /// The platform does not support the action.
    UnsupportedAction,
    /// Windows denied access to the target.
    AccessDenied,
    /// An operating system call failed.
    NativeFailed,
    /// The action exceeded its time limit.
    TimedOut,
    /// Too many actions are running, or the user holds keys that would change a shortcut.
    Busy,
}

impl ErrorCode {
    /// The name in the saved form.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidInput => "invalid-input",
            Self::PermissionDenied => "permission-denied",
            Self::NotFound => "not-found",
            Self::TargetChanged => "target-changed",
            Self::OpenFailed => "open-failed",
            Self::AppleScriptFailed => "apple-script-failed",
            Self::ScreenCaptureFailed => "screen-capture-failed",
            Self::InternalError => "internal-error",
            Self::UnsupportedAction => "unsupported-action",
            Self::AccessDenied => "access-denied",
            Self::NativeFailed => "native-failed",
            Self::TimedOut => "timed-out",
            Self::Busy => "busy",
        }
    }
}

crate::serde_object::object_serde! {
    "ErrorSpec";
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    /// The parts of an [`ActionError`].
    #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
    pub struct ErrorSpec {
        /// The category of the failure.
        pub code: ErrorCode,
        /// A message in English. An empty one is replaced by a default.
        pub diagnostic_message: String,
        /// The missing permission. Required for [`ErrorCode::PermissionDenied`] only.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        pub permission: Option<Permission>,
        /// The AppleScript error number, for script and Automation failures.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        pub apple_script_error_number: Option<i64>,
        /// The operating system error, for native failures.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        pub native_code: Option<i64>,
    }
}

/// Why an action failed. Its [`ErrorSpec`] has the code and the details.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ActionError(ErrorSpec);
impl ActionError {
    /// Checks that the optional fields suit the code.
    pub fn new(mut spec: ErrorSpec) -> Result<Self, CodecError> {
        if spec.code == ErrorCode::PermissionDenied {
            if spec.permission.is_none() {
                return Err(CodecError::invalid("permission-denied requires permission"));
            }
            if spec.permission != Some(Permission::Automation)
                && spec.apple_script_error_number.is_some()
            {
                return Err(CodecError::invalid(
                    "Only Automation denial accepts an AppleScript error number",
                ));
            }
        } else if spec.permission.is_some() {
            return Err(CodecError::invalid(
                "This error code does not accept permission",
            ));
        }
        if spec.apple_script_error_number.is_some()
            && !matches!(
                spec.code,
                ErrorCode::PermissionDenied | ErrorCode::AppleScriptFailed
            )
        {
            return Err(CodecError::invalid(
                "This error code does not accept an AppleScript error number",
            ));
        }
        if spec.native_code.is_some()
            && !matches!(spec.code, ErrorCode::AccessDenied | ErrorCode::NativeFailed)
        {
            return Err(CodecError::invalid(
                "This error code does not accept a native code",
            ));
        }
        let message = spec.diagnostic_message.trim();
        spec.diagnostic_message = if message.is_empty() {
            match spec.code {
                ErrorCode::InvalidInput => "Invalid input".into(),
                ErrorCode::PermissionDenied => format!(
                    "Permission denied: {}",
                    match spec.permission.unwrap() {
                        Permission::Accessibility => "accessibility",
                        Permission::Automation => "automation",
                        Permission::ScreenRecording => "screen-recording",
                    }
                ),
                ErrorCode::NotFound => "Not found".into(),
                ErrorCode::TargetChanged => "Target changed".into(),
                ErrorCode::OpenFailed => "Open failed".into(),
                ErrorCode::AppleScriptFailed => "AppleScript failed".into(),
                ErrorCode::ScreenCaptureFailed => "Screen capture failed".into(),
                ErrorCode::InternalError => "Internal error".into(),
                ErrorCode::UnsupportedAction => "Unsupported action".into(),
                ErrorCode::AccessDenied => "Native access denied".into(),
                ErrorCode::NativeFailed => "Native operation failed".into(),
                ErrorCode::TimedOut => "Action timed out".into(),
                ErrorCode::Busy => "Execution capacity is full".into(),
            }
        } else {
            message.into()
        };
        if let Some(number) = spec.apple_script_error_number
            && !spec.diagnostic_message.contains(APPLE_SCRIPT_ERROR_NUMBER)
        {
            spec.diagnostic_message
                .push_str(&format!(" ({APPLE_SCRIPT_ERROR_NUMBER} {number})"));
        }
        Ok(Self(spec))
    }

    /// The failure of a script. The number tells a denied permission from any other failure. Leave
    /// private text out of the message.
    pub fn apple_script_failure(number: Option<i64>, message: Option<&str>) -> Self {
        let (code, permission, diagnostic_message) = if number == Some(APPLE_EVENT_NOT_PERMITTED) {
            (
                ErrorCode::PermissionDenied,
                Some(Permission::Automation),
                String::new(),
            )
        } else {
            let message = message.map(|message| {
                message.trim_matches(|character: char| {
                    character.is_whitespace() || character == '\u{200b}'
                })
            });
            let message = message.filter(|message| !message.is_empty());
            let diagnostic = match (message, number) {
                (Some(message), Some(number)) => {
                    format!("{message} ({APPLE_SCRIPT_ERROR_NUMBER} {number})")
                }
                (Some(message), None) => message.into(),
                (None, Some(number)) => format!(
                    "AppleScript execution failed with {APPLE_SCRIPT_ERROR_NUMBER} {number}"
                ),
                (None, None) => "AppleScript execution failed".into(),
            };
            (ErrorCode::AppleScriptFailed, None, diagnostic)
        };
        Self::new(ErrorSpec {
            code,
            diagnostic_message,
            permission,
            apple_script_error_number: number,
            native_code: None,
        })
        .expect("AppleScript diagnostic fields")
    }

    fn simple(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::new(ErrorSpec {
            code,
            diagnostic_message: message.into(),
            permission: None,
            apple_script_error_number: None,
            native_code: None,
        })
        .expect("code without permission")
    }
    /// The code, message and optional fields.
    pub fn spec(&self) -> &ErrorSpec {
        &self.0
    }
}
impl std::fmt::Display for ActionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.diagnostic_message)
    }
}
impl std::error::Error for ActionError {}
impl<'de> Deserialize<'de> for ActionError {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let spec = ErrorSpec::deserialize(d)?;
        if spec.diagnostic_message.trim().is_empty() {
            return Err(D::Error::custom("diagnosticMessage must not be empty"));
        }
        Self::new(spec).map_err(D::Error::custom)
    }
}
/// Why an action had nothing to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
#[serde(rename_all = "kebab-case")]
pub enum SkipReason {
    /// No application is frontmost.
    NoFrontmostApplication,
    /// No window is focused.
    NoFocusedWindow,
}
crate::serde_object::object_serde! {
    "ActionResult";
    #[serde(
        tag = "status",
        rename_all = "kebab-case",
        rename_all_fields = "camelCase",
        deny_unknown_fields
    )]
    /// The result of an action. Success means that the system accepted the request.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
    pub enum ActionResult {
        /// The system accepted the request.
        Success {},
        /// There was nothing to act on.
        Skipped {
            /// What was missing.
            skip_reason: SkipReason,
        },
        /// The action failed.
        Failure {
            /// The failure.
            error: ActionError,
        },
    }
}
impl ActionResult {
    /// A successful result.
    pub fn success() -> Self {
        Self::Success {}
    }
    /// A failed result.
    pub fn failure(error: ActionError) -> Self {
        Self::Failure { error }
    }
}
fn valid_duration(value: Option<f64>) -> bool {
    value.is_none_or(|v| v.is_finite() && (0.0..9_223_372_036_854_775_808.0).contains(&v))
}
/// One attempt at a step of a plan.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attempt {
    required_permissions: BTreeSet<Permission>,
    is_fallback: bool,
    result: ActionResult,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_seconds: Option<f64>,
}
impl Attempt {
    /// Records an attempt. The duration must be finite and not negative.
    pub fn new(
        required_permissions: BTreeSet<Permission>,
        is_fallback: bool,
        result: ActionResult,
        duration_seconds: Option<f64>,
    ) -> Result<Self, CodecError> {
        if !valid_duration(duration_seconds) {
            return Err(CodecError::invalid(
                "durationSeconds must be finite, nonnegative and below 2^63",
            ));
        }
        Ok(Self {
            required_permissions,
            is_fallback,
            result,
            duration_seconds,
        })
    }
    /// The result of the attempt.
    pub fn result(&self) -> &ActionResult {
        &self.result
    }
    /// Whether the step was a fallback.
    pub fn is_fallback(&self) -> bool {
        self.is_fallback
    }
    /// The permissions that the step needed.
    pub fn required_permissions(&self) -> &BTreeSet<Permission> {
        &self.required_permissions
    }
    /// How long the attempt took in seconds, if it was measured.
    pub fn duration_seconds(&self) -> Option<f64> {
        self.duration_seconds
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawAttempt {
    required_permissions: Vec<Permission>,
    is_fallback: bool,
    result: ActionResult,
    #[serde(default, deserialize_with = "present")]
    duration_seconds: Option<f64>,
}
impl<'de> Deserialize<'de> for Attempt {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = RawAttempt::deserialize(crate::serde_object::Object(d))?;
        let permissions: BTreeSet<_> = raw.required_permissions.iter().copied().collect();
        if permissions.len() != raw.required_permissions.len() {
            return Err(D::Error::custom(
                "requiredPermissions must not contain duplicates",
            ));
        }
        Self::new(
            permissions,
            raw.is_fallback,
            raw.result,
            raw.duration_seconds,
        )
        .map_err(D::Error::custom)
    }
}
/// Every attempt at an action. It has at least one.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionExecutionReport {
    attempts: Vec<Attempt>,
}
impl ActionExecutionReport {
    /// Creates a report. Without attempts, it reports an internal failure.
    pub fn new(attempts: Vec<Attempt>) -> Self {
        if attempts.is_empty() {
            Self::without_attempts(
                ErrorCode::InternalError,
                "No execution attempts were recorded",
            )
        } else {
            Self { attempts }
        }
    }
    fn without_attempts(code: ErrorCode, message: &str) -> Self {
        Self {
            attempts: vec![
                Attempt::new(
                    BTreeSet::new(),
                    false,
                    ActionResult::failure(ActionError::simple(code, message)),
                    None,
                )
                .unwrap(),
            ],
        }
    }
    /// The attempts in order.
    pub fn attempts(&self) -> &[Attempt] {
        &self.attempts
    }
    /// The result of the last attempt.
    pub fn final_result(&self) -> &ActionResult {
        &self.attempts.last().expect("nonempty outcome").result
    }
    /// Whether a fallback ran.
    pub fn did_attempt_fallback(&self) -> bool {
        self.attempts.iter().any(|a| a.is_fallback)
    }
}
impl Serialize for ActionExecutionReport {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct View<'a> {
            final_result: &'a ActionResult,
            attempts: &'a [Attempt],
        }
        View {
            final_result: self.final_result(),
            attempts: &self.attempts,
        }
        .serialize(s)
    }
}
impl<'de> Deserialize<'de> for ActionExecutionReport {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Raw {
            final_result: ActionResult,
            attempts: Vec<Attempt>,
        }
        let raw = Raw::deserialize(crate::serde_object::Object(d))?;
        if raw.attempts.is_empty() {
            return Err(D::Error::custom("attempts must not be empty"));
        }
        let result = Self {
            attempts: raw.attempts,
        };
        if result.final_result() != &raw.final_result {
            return Err(D::Error::custom(
                "finalResult differs from the last attempt",
            ));
        }
        Ok(result)
    }
}
/// A call to [`ActionExecution`] out of order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExecutionError {
    /// The previous step has no result yet.
    StepOutstanding,
    /// The identifier does not belong to the outstanding step.
    InvalidStep,
    /// The duration is negative or not finite.
    InvalidDuration,
    /// Steps remain.
    NotFinished,
}

impl std::fmt::Display for ExecutionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::StepOutstanding => "the previous step has no result yet",
            Self::InvalidStep => "the step is not the outstanding one or cannot end this way",
            Self::InvalidDuration => "the duration is negative or not finite",
            Self::NotFinished => "steps remain",
        })
    }
}
impl std::error::Error for ExecutionError {}

enum ExecutionProgress {
    Running {
        steps: std::vec::IntoIter<Step>,
        attempts: Vec<Attempt>,
        pending: Option<PendingStep>,
    },
    Finished(ActionExecutionReport),
}

struct PendingStep {
    permission_hints: &'static [PermissionHint],
    is_fallback: bool,
}

/// What a macOS step needs before it can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[non_exhaustive]
#[serde(rename_all = "kebab-case")]
pub enum MacosPrerequisite {
    /// The Accessibility permission.
    Accessibility,
    /// The permission to post key events.
    SyntheticKeyEvents,
    /// A running System Events process.
    StartSystemEvents,
    /// The Automation permission.
    Automation,
    /// The Screen Recording permission.
    ScreenRecording,
}

/// Goes through the steps of a plan and collects their results.
///
/// Use it to perform the steps with your own code. Claim a step with
/// [`ActionExecution::next_step`], perform it and [`ActionExecution::record`] its result. The
/// execution ends at the first success. To stop early, drop it.
pub struct ActionExecution {
    platform: Platform,
    macos_synthetic_key_events_only: bool,
    progress: ExecutionProgress,
}
impl ActionExecution {
    /// Starts a plan.
    pub fn new(plan: Plan) -> Self {
        Self::from_steps(plan.steps, plan.platform)
    }

    /// Plans an action and starts the plan.
    pub fn for_action(action: &ActionRequest, platform: Platform) -> Self {
        Self::start(
            Plan::action_steps(action.kind(), action.input(), platform),
            platform,
        )
    }

    /// Starts a plan of your own steps. See [`Plan::from_steps`].
    pub fn from_steps(steps: Vec<Step>, platform: Platform) -> Self {
        Self::start(Plan::normalize_steps(steps, platform), platform)
    }

    fn start(steps: Vec<Step>, platform: Platform) -> Self {
        let macos_synthetic_key_events_only = platform == Platform::Macos
            && !steps.is_empty()
            && steps.iter().all(|step| {
                matches!(
                    step.method,
                    Method::KeyEvent { .. }
                        | Method::SystemKey { .. }
                        | Method::MacosEditingKey { .. }
                )
            });
        Self {
            platform,
            macos_synthetic_key_events_only,
            progress: ExecutionProgress::Running {
                steps: steps.into_iter(),
                attempts: vec![],
                pending: None,
            },
        }
    }
    /// The platform of the plan.
    pub fn platform(&self) -> Platform {
        self.platform
    }
    /// What a step of this execution needs on macOS, in order. Windows steps need nothing.
    pub fn macos_prerequisites(&self, step: &Step) -> impl Iterator<Item = MacosPrerequisite> {
        use MacosPrerequisite::{
            Accessibility, Automation, ScreenRecording, StartSystemEvents, SyntheticKeyEvents,
        };

        let control = if self.macos_synthetic_key_events_only {
            SyntheticKeyEvents
        } else {
            Accessibility
        };
        let start_system_events = matches!(
            step.method,
            Method::AppleScript {
                launches_system_events: true,
                ..
            }
        );
        step.method
            .permission_hints(self.platform)
            .iter()
            .flat_map(move |hint| {
                let (start, check) = match hint.permission {
                    Permission::Accessibility => (None, control),
                    Permission::Automation => {
                        (start_system_events.then_some(StartSystemEvents), Automation)
                    }
                    Permission::ScreenRecording => (None, ScreenRecording),
                };
                start.into_iter().chain([check])
            })
    }
    /// Claims the next step, or returns `None` once a result is final.
    pub fn next_step(&mut self) -> Result<Option<(u64, Step)>, ExecutionError> {
        let ExecutionProgress::Running {
            steps,
            attempts,
            pending,
        } = &mut self.progress
        else {
            return Ok(None);
        };
        if pending.is_some() {
            return Err(ExecutionError::StepOutstanding);
        }
        let Some(step) = steps.next() else {
            let report = match self.platform {
                Platform::Macos => ActionExecutionReport::without_attempts(
                    ErrorCode::UnsupportedAction,
                    "Action is unsupported on macOS",
                ),
                Platform::Windows => ActionExecutionReport::without_attempts(
                    ErrorCode::UnsupportedAction,
                    "Action is unsupported on Windows",
                ),
            };
            self.progress = ExecutionProgress::Finished(report);
            return Ok(None);
        };
        *pending = Some(PendingStep {
            permission_hints: step.method.permission_hints(self.platform),
            is_fallback: step.is_fallback,
        });
        Ok(Some((attempts.len() as u64 + 1, step)))
    }
    /// The identifier of the claimed step until its result is recorded.
    pub fn pending_step_id(&self) -> Option<u64> {
        match &self.progress {
            ExecutionProgress::Running {
                attempts,
                pending: Some(_),
                ..
            } => Some(attempts.len() as u64 + 1),
            _ => None,
        }
    }

    /// Records the result of the claimed step, and how long it took in seconds.
    pub fn record(
        &mut self,
        id: u64,
        result: ActionResult,
        duration: Option<f64>,
    ) -> Result<(), ExecutionError> {
        if self.pending_step_id() != Some(id) {
            return Err(ExecutionError::InvalidStep);
        }
        let ExecutionProgress::Running {
            steps,
            attempts,
            pending,
        } = &mut self.progress
        else {
            return Err(ExecutionError::InvalidStep);
        };
        if !valid_duration(duration) {
            return Err(ExecutionError::InvalidDuration);
        }
        let PendingStep {
            permission_hints,
            is_fallback,
        } = pending.take().expect("the current step has been claimed");
        let attempt = Attempt {
            required_permissions: permission_hints
                .iter()
                .map(|hint| hint.permission)
                .collect(),
            is_fallback,
            result,
            duration_seconds: duration,
        };
        let succeeded = matches!(attempt.result(), ActionResult::Success {});
        attempts.push(attempt);
        if succeeded || steps.as_slice().is_empty() {
            self.progress =
                ExecutionProgress::Finished(ActionExecutionReport::new(std::mem::take(attempts)));
        }
        Ok(())
    }
    /// The report of a finished execution.
    pub fn report(&self) -> Result<ActionExecutionReport, ExecutionError> {
        self.report_ref().cloned()
    }
    /// The report of a finished execution, without a copy.
    pub fn report_ref(&self) -> Result<&ActionExecutionReport, ExecutionError> {
        match &self.progress {
            ExecutionProgress::Finished(report) => Ok(report),
            ExecutionProgress::Running { .. } => Err(ExecutionError::NotFinished),
        }
    }
    /// The report, ending the use of the execution.
    pub fn into_report(self) -> Result<ActionExecutionReport, ExecutionError> {
        match self.progress {
            ExecutionProgress::Finished(report) => Ok(report),
            ExecutionProgress::Running { .. } => Err(ExecutionError::NotFinished),
        }
    }
    /// Whether to tell the user that Automation was denied, with the AppleScript error number if
    /// there was one. It is `None` if the action succeeded in another way or if a denied
    /// Accessibility permission is the later problem.
    pub fn automation_denial(&self) -> Result<Option<Option<i64>>, ExecutionError> {
        let report = self.report_ref()?;
        if matches!(report.final_result(), ActionResult::Success {}) {
            return Ok(None);
        }
        let is_denial = |spec: &ErrorSpec, permission| {
            spec.code == ErrorCode::PermissionDenied && spec.permission == Some(permission)
        };
        let mut failures = report
            .attempts()
            .iter()
            .rev()
            .filter_map(|attempt| match attempt.result() {
                ActionResult::Failure { error } => Some(error.spec()),
                _ => None,
            })
            .peekable();
        if failures
            .peek()
            .is_some_and(|spec| is_denial(spec, Permission::Accessibility))
        {
            return Ok(None);
        }
        let mut denials = failures.filter(|spec| is_denial(spec, Permission::Automation));
        Ok(denials.next().map(|latest| {
            latest
                .apple_script_error_number
                .or_else(|| denials.find_map(|spec| spec.apple_script_error_number))
        }))
    }
}
