use crate::ActionResult;
use crate::ErrorCode;
use crate::macos::keys::native::{EditingPost, post_editing_shortcut, post_keyboard, post_system};
use crate::macos::{
    failure,
    run::{ActionRun, DispatchError},
};
use crate::{DisplayTarget, Method, Permission, PlacementRequest};
use objc2::MainThreadMarker;
use std::panic::{AssertUnwindSafe, catch_unwind};
use window_management::{Error, Window};

pub(crate) mod application;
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
        self.perform_native_step(id, check, |_, request| {
            window_result(
                Window::focused().and_then(|window| window.place(*request)),
                Some(request.display),
            )
        })
    }

    /// Performs a native step with host-defined handling for a window placement instruction.
    /// The placement callback runs synchronously on the main thread, outside the run lock.
    /// It receives the planned request and returns the result to stage. A panicking callback
    /// stages an internal failure. Other instructions follow `Self::perform_step`.
    pub fn perform_step_with_placement(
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
        place: impl FnOnce(MainThreadMarker, &PlacementRequest) -> ActionResult,
    ) -> Result<(), DispatchError> {
        let main = MainThreadMarker::new();
        let on_main_thread = Some(main.is_some());

        let method = self.take_native_step(id, on_main_thread, check.is_some())?;
        let result = execute(
            main,
            method,
            || check.is_some_and(|check| catch_unwind(AssertUnwindSafe(check)).unwrap_or(false)),
            place,
        );
        self.finish_native_step(id, result);
        Ok(())
    }
}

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
            desktop_applications::macos::ApplicationControl::Hide,
            check,
        ),
        Method::TerminateFrontmostApplication {} => application::control_frontmost(
            require_main(),
            desktop_applications::macos::ApplicationControl::Terminate,
            check,
        ),
        Method::WindowPlacement { request } => place(require_main(), &request),
        _ => {
            require_main();
            window_result(control_focused_window(method), None)
        }
    }
}

fn posting_result(posted: bool, message: &str) -> ActionResult {
    if posted {
        ActionResult::success()
    } else {
        failure(ErrorCode::InternalError, message, None)
    }
}

fn control_focused_window(method: Method) -> Result<(), Error> {
    let window = Window::focused()?;
    match method {
        Method::WindowMove { request } => window.move_to_display(request),
        Method::WindowClose {} => window.close(),
        Method::WindowMinimize {} => window.set_minimized(true),
        Method::WindowToggleFullScreen {} => window.set_full_screen(!window.is_full_screen()?),
        _ => unreachable!("only focused window methods are admitted"),
    }
}

fn window_result(result: Result<(), Error>, display: Option<DisplayTarget>) -> ActionResult {
    match result {
        Ok(()) => ActionResult::success(),
        Err(Error::PermissionDenied) => failure(
            ErrorCode::PermissionDenied,
            "",
            Some(Permission::Accessibility),
        ),
        Err(Error::WindowNotFound) => ActionResult::Skipped {
            skip_reason: crate::SkipReason::NoFocusedWindow,
        },
        Err(Error::DisplayNotFound) => failure(
            ErrorCode::NotFound,
            match display {
                Some(display) => format!("Window display not found: {display:?}"),
                None => "Window display not found".into(),
            },
            None,
        ),
        Err(error) => failure(
            ErrorCode::InternalError,
            format!("Focused-window action failed: {error}"),
            None,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macos::AdvanceOutcome;
    use crate::{ExecutionError, Method, Permission, Platform, SkipReason, Step};

    fn step(method: Method, is_fallback: bool) -> Step {
        Step {
            method,
            is_fallback,
        }
    }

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

    #[test]
    fn outcome_and_report_classify_automation_denial_after_fallback() {
        use crate::{ActionError, ActionKind, ActionRequest};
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

    #[test]
    fn window_errors_keep_their_result_categories() {
        for (error, expected) in [
            (
                Error::PermissionDenied,
                failure(
                    ErrorCode::PermissionDenied,
                    "",
                    Some(Permission::Accessibility),
                ),
            ),
            (
                Error::WindowNotFound,
                ActionResult::Skipped {
                    skip_reason: SkipReason::NoFocusedWindow,
                },
            ),
            (
                Error::DisplayNotFound,
                failure(
                    ErrorCode::NotFound,
                    "Window display not found: OrderedIndex { ordered_index: 2 }",
                    None,
                ),
            ),
            (
                Error::System(-25205),
                failure(
                    ErrorCode::InternalError,
                    "Focused-window action failed: the system returned error -25205",
                    None,
                ),
            ),
        ] {
            let display = Some(DisplayTarget::OrderedIndex { ordered_index: 2 });
            assert_eq!(window_result(Err(error), display), expected);
        }
    }
}
