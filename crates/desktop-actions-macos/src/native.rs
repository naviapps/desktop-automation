#[cfg(target_os = "macos")]
use crate::macos_keys::native::{EditingPost, post_editing_shortcut, post_keyboard, post_system};
use crate::{
    failure,
    run::{ActionRun, DispatchError},
};
#[cfg(any(target_os = "macos", test))]
use desktop_actions::ActionResult;
use desktop_actions::ErrorCode;
#[cfg(target_os = "macos")]
use desktop_actions::{DisplayTarget, Method, Permission, PlacementRequest};
#[cfg(target_os = "macos")]
use objc2::MainThreadMarker;
#[cfg(target_os = "macos")]
use std::panic::{AssertUnwindSafe, catch_unwind};
#[cfg(target_os = "macos")]
use window_management_macos::{AXError, DisplayFallback, place_focused_window};

#[cfg(target_os = "macos")]
pub(crate) mod application;
#[cfg(target_os = "macos")]
mod workspace;

impl ActionRun {
    /// Performs the claimed keyboard, focused-window, workspace or frontmost application
    /// instruction and stages its result for the next advance.
    ///
    /// Call after obtaining permission and host approval. Layout-aware editing, window,
    /// workspace and frontmost application instructions require the main thread.
    /// Keyboard, workspace and application control require a same-thread check
    /// that returns true to proceed. A rejecting or panicking check stages a failure
    /// without requesting the effect. The check can run under the posting lock and must
    /// not dispatch another keyboard instruction.
    ///
    /// Callbacks run without the run lock. An unavailable instruction remains outstanding.
    /// The staged result, including any diagnostic, is available in the execution report.
    pub fn perform_step(
        &self,
        id: u64,
        check: Option<&dyn Fn() -> bool>,
    ) -> Result<(), DispatchError> {
        self.perform_native_step(
            id,
            check,
            #[cfg(target_os = "macos")]
            |main, request| {
                place_focused_window(main, *request, DisplayFallback::None)
                    .map_or_else(map_placement_error, |()| ActionResult::success())
            },
        )
    }

    /// Performs a native step with host-defined handling for a window placement instruction.
    /// The placement callback runs synchronously on the main thread, outside the run lock.
    /// It receives the planned request and returns the result to stage. A panicking callback
    /// stages an internal failure. Other instructions follow `Self::perform_step`.
    #[cfg(target_os = "macos")]
    pub fn perform_step_with_window_placement(
        &self,
        id: u64,
        check: Option<&dyn Fn() -> bool>,
        place: impl FnOnce(MainThreadMarker, &PlacementRequest) -> ActionResult,
    ) -> Result<(), DispatchError> {
        self.perform_native_step(id, check, |main, request| {
            catch_unwind(AssertUnwindSafe(|| place(main, request))).unwrap_or_else(|_| {
                failure(
                    ErrorCode::InternalError,
                    "Native window placement callback failed.",
                    None,
                )
            })
        })
    }

    fn perform_native_step(
        &self,
        id: u64,
        check: Option<&dyn Fn() -> bool>,
        #[cfg(target_os = "macos")] place: impl FnOnce(
            MainThreadMarker,
            &PlacementRequest,
        ) -> ActionResult,
    ) -> Result<(), DispatchError> {
        #[cfg(target_os = "macos")]
        let main = MainThreadMarker::new();
        #[cfg(target_os = "macos")]
        let on_main_thread = Some(main.is_some());
        #[cfg(not(target_os = "macos"))]
        let on_main_thread = None;

        let method = self.take_native_step(id, on_main_thread, check.is_some())?;
        #[cfg(target_os = "macos")]
        let result = execute(
            main,
            method,
            || check.is_some_and(|check| catch_unwind(AssertUnwindSafe(check)).unwrap_or(false)),
            place,
        );
        #[cfg(not(target_os = "macos"))]
        let result = {
            let _ = method;
            failure(
                ErrorCode::UnsupportedAction,
                "This instruction requires macOS.",
                None,
            )
        };
        self.finish_native_step(id, result);
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn execute(
    main: Option<MainThreadMarker>,
    method: Method,
    check: impl FnMut() -> bool,
    place: impl FnOnce(MainThreadMarker, &PlacementRequest) -> ActionResult,
) -> ActionResult {
    const KEY_POST_FAILURE: &str = "Failed to post key stroke event";
    let require_main = || main.expect("dispatch requires the main thread");
    match method {
        Method::KeyEvent {
            key_code,
            modifiers,
        } => posting_result(post_keyboard(key_code, modifiers, check), KEY_POST_FAILURE),
        Method::SystemKey { code } => {
            posting_result(post_system(code, check), "Failed to post system key event")
        }
        Method::MacosEditingKey { letter, shift } => {
            match post_editing_shortcut(require_main(), letter, shift, check) {
                EditingPost::Posted => ActionResult::success(),
                EditingPost::LayoutUnavailable => failure(
                    ErrorCode::UnsupportedAction,
                    "The current keyboard layout cannot safely perform this editing action.",
                    None,
                ),
                EditingPost::Failed => failure(ErrorCode::InternalError, KEY_POST_FAILURE, None),
            }
        }
        Method::OpenUrl { .. } | Method::OpenFolder { .. } | Method::RunShortcut { .. } => {
            workspace::perform(require_main(), method, check)
        }
        Method::HideFrontmostApplication {} => application::control_frontmost(
            require_main(),
            desktop_applications_macos::ApplicationControl::Hide,
            check,
        ),
        Method::TerminateFrontmostApplication {} => application::control_frontmost(
            require_main(),
            desktop_applications_macos::ApplicationControl::Terminate,
            check,
        ),
        Method::WindowPlacement { request } => place(require_main(), &request),
        _ => execute_window(require_main(), method),
    }
}

#[cfg(target_os = "macos")]
fn posting_result(posted: bool, message: &str) -> ActionResult {
    if posted {
        ActionResult::success()
    } else {
        failure(ErrorCode::InternalError, message, None)
    }
}

#[cfg(target_os = "macos")]
fn execute_window(main: MainThreadMarker, method: Method) -> ActionResult {
    use FocusedWindowCommand::{Close, Minimize, ToggleFullScreen};
    use window_management_macos::{
        FocusedWindowCommand, move_focused_window, perform_focused_window_command,
    };

    let command = |command, operation| {
        perform_focused_window_command(main, command)
            .map_err(|error| map_accessibility_error(operation, error))
    };
    match method {
        Method::WindowMove { request } => {
            move_focused_window(main, request, DisplayFallback::None).map_err(map_placement_error)
        }
        Method::WindowClose {} => command(Close, "requestClose"),
        Method::WindowMinimize {} => command(Minimize, "setMinimized"),
        Method::WindowToggleFullScreen {} => command(ToggleFullScreen, "setFullScreen"),
        _ => unreachable!("only focused window methods are admitted"),
    }
    .map_or_else(|error| error, |()| ActionResult::success())
}

#[cfg(target_os = "macos")]
fn map_placement_error(error: window_management_macos::WindowPlacementError) -> ActionResult {
    use window_management_macos::WindowPlacementError;

    let (operation, error) = match error {
        WindowPlacementError::ReadFrame(error) => ("readFrame", error),
        WindowPlacementError::SetFrame(error) => ("setFrame", error),
        WindowPlacementError::DisplayNotFound(target) => {
            let screen = match target {
                DisplayTarget::Main {} => "main".into(),
                DisplayTarget::ContainingWindow {} => "containingWindow".into(),
                DisplayTarget::Point { x, y } => format!("point(({x:?}, {y:?}))"),
                DisplayTarget::DisplayIdentifier { display_identifier } => {
                    format!("displayIdentifier({display_identifier})")
                }
                DisplayTarget::OrderedIndex { ordered_index } => {
                    format!("orderedIndex({ordered_index})")
                }
            };
            return failure(
                ErrorCode::NotFound,
                format!("Window screen not found: {screen}"),
                None,
            );
        }
    };
    map_accessibility_error(operation, error)
}

#[cfg(target_os = "macos")]
fn map_accessibility_error(
    operation: &str,
    error: window_management_macos::AccessibilityError,
) -> ActionResult {
    use desktop_actions::SkipReason;
    use window_management_macos::AccessibilityError;

    match error {
        AccessibilityError::AccessibilityNotTrusted => failure(
            ErrorCode::PermissionDenied,
            "",
            Some(Permission::Accessibility),
        ),
        AccessibilityError::ApplicationUnavailable | AccessibilityError::WindowUnavailable => {
            ActionResult::Skipped {
                skip_reason: SkipReason::NoFocusedWindow,
            }
        }
        AccessibilityError::InvalidAccessibilityValue => windowing_failure(format_args!(
            "invalid Accessibility window value during {operation}"
        )),
        AccessibilityError::UnsupportedOperation => windowing_failure(format_args!(
            "unsupported Accessibility window operation: {operation}"
        )),
        AccessibilityError::Native(status) => windowing_failure(format_args!(
            "Accessibility window operation failed: {operation}: {}",
            accessibility_status(status)
        )),
    }
}

#[cfg(target_os = "macos")]
fn windowing_failure(reason: impl std::fmt::Display) -> ActionResult {
    failure(
        ErrorCode::InternalError,
        format!("Focused-window action failed: {reason}"),
        None,
    )
}

#[cfg(target_os = "macos")]
fn accessibility_status(status: AXError) -> &'static str {
    match status {
        AXError::Success => "unexpectedSuccess",
        AXError::Failure => "failure",
        AXError::IllegalArgument => "illegalArgument",
        AXError::InvalidUIElement => "invalidUIElement",
        AXError::InvalidUIElementObserver => "invalidUIElementObserver",
        AXError::CannotComplete => "cannotComplete",
        AXError::AttributeUnsupported => "attributeUnsupported",
        AXError::ActionUnsupported => "actionUnsupported",
        AXError::NotificationUnsupported => "notificationUnsupported",
        AXError::NotImplemented => "notImplemented",
        AXError::NotificationAlreadyRegistered => "notificationAlreadyRegistered",
        AXError::NotificationNotRegistered => "notificationNotRegistered",
        AXError::APIDisabled => "apiDisabled",
        AXError::NoValue => "noValue",
        AXError::ParameterizedAttributeUnsupported => "parameterizedAttributeUnsupported",
        AXError::NotEnoughPrecision => "notEnoughPrecision",
        _ => "unrecognizedAXError",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AdvanceOutcome;
    use desktop_actions::{ExecutionError, Method, Permission, Platform, SkipReason, Step};

    fn step(method: Method, is_fallback: bool) -> Step {
        Step {
            method,
            is_fallback,
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_panicking_proceed_check_stages_a_recordable_failure() {
        let run = ActionRun::from_draft(
            br#"{"kind":"action.keyboard.shortcut","input":"cmd+c"}"#,
            Platform::Macos,
        );
        let first = run.advance(0, AdvanceOutcome::Begin).unwrap().unwrap();
        run.perform_step(first.id, Some(&|| panic!("host check failed")))
            .unwrap();
        assert!(
            run.advance(first.id, AdvanceOutcome::Commit)
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            run.report().unwrap().outcome.final_result(),
            ActionResult::Failure { error } if error.spec().code == ErrorCode::InternalError
        ));
    }

    #[test]
    fn current_step_survives_rejected_advances_and_keeps_its_native_result() {
        use AdvanceOutcome::{Begin, Commit, Denied, DispatchFailed};

        let run = ActionRun::from_steps(
            vec![
                step(Method::WindowClose {}, false),
                step(Method::WindowMinimize {}, true),
                step(Method::HideFrontmostApplication {}, true),
            ],
            Platform::Macos,
        );
        let skipped = ActionResult::Skipped {
            skip_reason: SkipReason::NoFocusedWindow,
        };
        let dispatch = |id| run.perform_step(id, Some(&|| false));
        let invalid = Err(ExecutionError::InvalidStep);

        assert!(matches!(run.outcome(), Err(ExecutionError::NotFinished)));
        assert!(matches!(dispatch(1), Err(DispatchError::InvalidStep)));
        assert_eq!(run.advance(1, Begin), invalid);
        assert_eq!(run.advance(0, Commit), invalid);
        assert_eq!(run.advance(0, Begin).unwrap().unwrap().id, 1);
        assert_eq!(run.advance(0, Begin), invalid);
        assert_eq!(run.advance(1, Commit), invalid);
        assert_eq!(run.advance(1, Denied(Permission::Automation)), invalid);
        assert!(matches!(dispatch(2), Err(DispatchError::InvalidStep)));
        assert!(matches!(dispatch(1), Err(DispatchError::Unavailable(_))));
        // Consume the exact method without invoking a native effect.
        assert!(matches!(
            run.take_native_step(1, Some(true), false),
            Ok(Method::WindowClose {})
        ));
        assert!(matches!(dispatch(1), Err(DispatchError::InvalidStep)));
        assert_eq!(run.advance(1, Commit), invalid);
        assert_eq!(run.advance(1, DispatchFailed), invalid);
        run.finish_native_step(1, skipped.clone());
        assert!(matches!(run.outcome(), Err(ExecutionError::NotFinished)));
        assert_eq!(run.advance(1, DispatchFailed), invalid);
        assert_eq!(run.advance(2, Commit), invalid);

        assert_eq!(run.advance(1, Commit).unwrap().unwrap().id, 2);
        assert_eq!(run.advance(1, Commit), invalid);
        assert!(matches!(dispatch(1), Err(DispatchError::InvalidStep)));
        assert!(matches!(dispatch(2), Err(DispatchError::Unavailable(_))));
        assert_eq!(
            run.advance(2, Denied(Permission::Accessibility))
                .unwrap()
                .unwrap()
                .id,
            3
        );
        assert!(matches!(dispatch(2), Err(DispatchError::InvalidStep)));
        assert!(matches!(dispatch(3), Err(DispatchError::Unavailable(_))));
        assert!(run.advance(3, DispatchFailed).unwrap().is_none());
        assert_eq!(run.advance(0, Begin), invalid);
        assert_eq!(run.advance(3, Commit), invalid);

        let report = run.report().unwrap();
        let outcome = run.outcome().unwrap();
        assert_eq!(&outcome.final_result, report.outcome.final_result());
        assert_eq!(
            serde_json::to_value(outcome).unwrap(),
            serde_json::json!({
                "finalResult": report.outcome.final_result(),
                "notifyAutomationDenied": false,
            })
        );
        let attempts = report.outcome.attempts();
        assert_eq!(attempts.len(), 3);
        assert_eq!(attempts[0].result(), &skipped);
        assert!(!attempts[0].is_fallback());
        assert_eq!(
            attempts[1].result(),
            &failure(
                ErrorCode::PermissionDenied,
                "",
                Some(Permission::Accessibility)
            )
        );
        assert!(attempts[1].is_fallback());
        assert_eq!(
            attempts[2].result(),
            &failure(
                ErrorCode::InternalError,
                "Native action dispatch failed.",
                None
            )
        );
        for attempt in attempts {
            let serialized = serde_json::to_value(attempt).unwrap();
            let duration = serialized["durationSeconds"].as_f64().unwrap();
            assert!(duration.is_finite() && duration >= 0.0);
        }
        assert_eq!(
            serde_json::to_value(&attempts[0]).unwrap()["requiredPermissions"],
            serde_json::json!(["accessibility"])
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn outcome_and_report_classify_automation_denial_after_fallback() {
        use desktop_actions::{ActionError, ActionKind, ActionRequest};
        use std::time::Duration;

        let action = ActionRequest::new(ActionKind::ShowDesktop, None).unwrap();
        let wait = Duration::from_millis(20);
        for (resolution, final_result, automation_error_number) in [
            (
                AdvanceOutcome::Denied(Permission::Accessibility),
                failure(
                    ErrorCode::PermissionDenied,
                    "",
                    Some(Permission::Accessibility),
                ),
                None,
            ),
            (
                AdvanceOutcome::DispatchFailed,
                failure(
                    ErrorCode::InternalError,
                    "Native action dispatch failed.",
                    None,
                ),
                Some(-1743),
            ),
        ] {
            let run = ActionRun::for_action(&action, Platform::Macos);
            let primary = run.advance(0, AdvanceOutcome::Begin).unwrap().unwrap();
            assert!(matches!(
                run.take_subprocess_step(primary.id),
                Ok(Method::AppleScript { .. })
            ));
            std::thread::sleep(wait);
            let denial =
                ActionResult::failure(ActionError::apple_script_failure(Some(-1743), None));
            run.finish_native_step(primary.id, denial.clone());
            let fallback = run
                .advance(primary.id, AdvanceOutcome::Commit)
                .unwrap()
                .unwrap();
            assert!(matches!(run.outcome(), Err(ExecutionError::NotFinished)));
            assert!(run.advance(fallback.id, resolution).unwrap().is_none());

            let outcome = run.outcome().unwrap();
            let report = run.report().unwrap();
            assert_eq!(outcome.final_result, final_result);
            assert_eq!(&outcome.final_result, report.outcome.final_result());
            assert_eq!(outcome.automation_error_number, automation_error_number);
            assert_eq!(
                outcome.automation_error_number,
                report.automation_error_number
            );
            assert_eq!(
                outcome.notify_automation_denied,
                automation_error_number.is_some()
            );
            assert_eq!(
                outcome.notify_automation_denied,
                report.notify_automation_denied
            );
            assert_eq!(
                serde_json::to_value(outcome)
                    .unwrap()
                    .get("automationErrorNumber"),
                automation_error_number
                    .map(serde_json::Value::from)
                    .as_ref()
            );
            let [primary, fallback] = report.outcome.attempts() else {
                panic!("expected both primary and fallback attempts");
            };
            assert!(!primary.is_fallback());
            assert!(fallback.is_fallback());
            assert_eq!(primary.result(), &denial);
            assert_eq!(fallback.result(), &final_result);
            let primary = serde_json::to_value(primary).unwrap();
            let fallback = serde_json::to_value(fallback).unwrap();
            assert_eq!(
                primary["requiredPermissions"],
                serde_json::json!(["accessibility", "automation"])
            );
            assert_eq!(
                fallback["requiredPermissions"],
                serde_json::json!(["accessibility"])
            );
            assert!(primary["durationSeconds"].as_f64().unwrap() >= wait.as_secs_f64());
        }
    }

    #[test]
    fn workspace_step_requires_a_check_and_preserves_the_claim_on_rejection() {
        let run = ActionRun::from_steps(
            vec![step(
                Method::OpenFolder {
                    value: "  /fixture  ".into(),
                },
                false,
            )],
            Platform::Macos,
        );
        assert_eq!(
            run.advance(0, AdvanceOutcome::Begin).unwrap().unwrap().id,
            1
        );
        assert!(matches!(
            run.take_native_step(1, Some(true), false),
            Err(DispatchError::InvalidStep)
        ));
        let method = run.take_native_step(1, Some(true), true);
        assert!(matches!(method, Ok(Method::OpenFolder { value }) if value == "/fixture"));
        run.finish_native_step(1, ActionResult::success());
        assert!(run.advance(1, AdvanceOutcome::Commit).unwrap().is_none());
        assert!(matches!(
            run.perform_step(1, Some(&|| false)),
            Err(DispatchError::InvalidStep)
        ));
    }

    #[test]
    fn launch_completion_can_only_stage_the_claim_that_started_it() {
        let run = ActionRun::from_steps(
            ["First", "Second"]
                .into_iter()
                .map(|value| {
                    step(
                        Method::LaunchApplication {
                            value: value.into(),
                        },
                        false,
                    )
                })
                .collect(),
            Platform::Macos,
        );
        let advance = |id| run.advance(id, AdvanceOutcome::Commit);
        assert_eq!(
            run.advance(0, AdvanceOutcome::Begin).unwrap().unwrap().id,
            1
        );
        assert!(matches!(
            run.perform_step(1, Some(&|| false)),
            Err(DispatchError::InvalidStep)
        ));
        assert!(matches!(
            run.take_application_launch(1, Some(true)),
            Ok(Method::LaunchApplication { value }) if value == "First"
        ));
        let first = run.native_completion(1);
        assert_eq!(advance(1), Err(ExecutionError::InvalidStep));
        assert!(first.finish(failure(ErrorCode::OpenFailed, "Failed to open", None)));
        assert!(!first.finish(ActionResult::success()));
        assert_eq!(advance(1).unwrap().unwrap().id, 2);
        assert!(matches!(
            run.take_application_launch(2, Some(true)),
            Ok(Method::LaunchApplication { value }) if value == "Second"
        ));
        assert!(!first.finish(ActionResult::success()));
        assert_eq!(advance(2), Err(ExecutionError::InvalidStep));
        let second = run.native_completion(2);
        drop(run);
        assert!(!second.finish(ActionResult::success()));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn placement_failures_retain_result_categories_and_native_operation() {
        use window_management_macos::{AccessibilityError, WindowPlacementError};

        assert_eq!(
            map_placement_error(WindowPlacementError::ReadFrame(
                AccessibilityError::AccessibilityNotTrusted
            )),
            failure(
                ErrorCode::PermissionDenied,
                "",
                Some(Permission::Accessibility)
            )
        );
        assert_eq!(
            map_placement_error(WindowPlacementError::SetFrame(
                AccessibilityError::WindowUnavailable
            )),
            ActionResult::Skipped {
                skip_reason: SkipReason::NoFocusedWindow
            }
        );
        assert_eq!(
            map_placement_error(WindowPlacementError::ReadFrame(
                AccessibilityError::InvalidAccessibilityValue
            )),
            failure(
                ErrorCode::InternalError,
                "Focused-window action failed: invalid Accessibility window value during readFrame",
                None
            )
        );
        assert_eq!(
            map_placement_error(WindowPlacementError::SetFrame(AccessibilityError::Native(
                AXError::AttributeUnsupported
            ))),
            failure(
                ErrorCode::InternalError,
                "Focused-window action failed: Accessibility window operation failed: setFrame: attributeUnsupported",
                None
            )
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn command_failures_retain_result_categories_and_operation() {
        use window_management_macos::AccessibilityError;

        for operation in ["requestClose", "setMinimized", "setFullScreen"] {
            assert_eq!(
                map_accessibility_error(operation, AccessibilityError::AccessibilityNotTrusted),
                failure(
                    ErrorCode::PermissionDenied,
                    "",
                    Some(Permission::Accessibility)
                ),
            );
            assert_eq!(
                map_accessibility_error(operation, AccessibilityError::ApplicationUnavailable),
                ActionResult::Skipped {
                    skip_reason: SkipReason::NoFocusedWindow
                },
            );
            assert_eq!(
                map_accessibility_error(operation, AccessibilityError::UnsupportedOperation),
                windowing_failure(format_args!(
                    "unsupported Accessibility window operation: {operation}"
                )),
            );
            assert_eq!(
                map_accessibility_error(operation, AccessibilityError::InvalidAccessibilityValue),
                windowing_failure(format_args!(
                    "invalid Accessibility window value during {operation}"
                )),
            );
            assert_eq!(
                map_accessibility_error(
                    operation,
                    AccessibilityError::Native(AXError::CannotComplete)
                ),
                windowing_failure(format_args!(
                    "Accessibility window operation failed: {operation}: cannotComplete"
                )),
            );
        }
    }
}
