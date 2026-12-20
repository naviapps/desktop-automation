use super::{Capture, Control, Outcome, Request, Status};
use desktop_actions::{ActionError, ActionResult, ErrorCode, ErrorSpec, Method};

pub(in crate::subprocess) fn perform_step(
    control: Option<&Control>,
    method: Method,
) -> ActionResult {
    let (request, failure): (_, fn(Option<Outcome>) -> ActionError) = match method {
        Method::AppleScript { source, .. } => (
            Request {
                executable: "/usr/bin/osascript".into(),
                arguments: vec!["-l".into(), "AppleScript".into(), "-e".into(), source],
                capture: Capture::AppleScriptError,
                maximum_output_bytes: 65_536,
                timeout_nanoseconds: None,
            },
            apple_script_failure,
        ),
        Method::ScreenCapture { arguments } => (
            Request {
                executable: "/usr/sbin/screencapture".into(),
                arguments,
                capture: Capture::None,
                maximum_output_bytes: 0,
                timeout_nanoseconds: None,
            },
            screen_capture_failure,
        ),
        _ => unreachable!("only subprocess methods are admitted"),
    };
    let outcome = control.and_then(|control| control.run(request));
    complete(outcome, failure)
}

fn complete(outcome: Option<Outcome>, failure: fn(Option<Outcome>) -> ActionError) -> ActionResult {
    if let Some(Outcome {
        status: Status::Exited,
        termination_status: Some(0),
        ..
    }) = outcome
    {
        return ActionResult::success();
    }
    ActionResult::failure(failure(outcome))
}

fn apple_script_failure(outcome: Option<Outcome>) -> ActionError {
    match outcome {
        Some(Outcome {
            status: Status::Exited | Status::Signaled,
            error_number,
            ..
        }) => ActionError::apple_script_failure(error_number, None),
        _ => {
            ActionError::apple_script_failure(None, Some("AppleScript process could not complete"))
        }
    }
}

fn screen_capture_failure(outcome: Option<Outcome>) -> ActionError {
    let diagnostic_message = outcome
        .and_then(|outcome| outcome.termination_status)
        .map_or_else(String::new, |status| {
            format!("Screen capture failed with termination status {status}")
        });
    ActionError::new(ErrorSpec {
        code: ErrorCode::ScreenCaptureFailed,
        diagnostic_message,
        permission: None,
        apple_script_error_number: None,
        native_code: None,
    })
    .expect("screen capture diagnostic fields")
}

#[cfg(test)]
mod tests {
    use super::*;
    use desktop_actions::Permission;
    use std::{
        io,
        process::Command,
        thread,
        time::{Duration, Instant},
    };

    fn owned_script(source: impl Into<String>) -> Method {
        Method::AppleScript {
            source: source.into(),
            launches_system_events: false,
            uses_accessibility: false,
        }
    }

    #[test]
    fn owned_apple_script_succeeds() {
        let control = Control::new().unwrap();
        let result = perform_step(Some(&control), owned_script("return 1 + 1"));
        assert_eq!(result, ActionResult::success());
    }

    #[test]
    fn screen_capture_completion_reports_only_the_termination_status() {
        for (status, termination_status, expected_message) in [
            (Status::Exited, Some(0), None),
            (
                Status::Exited,
                Some(2),
                Some("Screen capture failed with termination status 2"),
            ),
            (
                Status::Signaled,
                Some(15),
                Some("Screen capture failed with termination status 15"),
            ),
            (Status::ExecutionFailed, None, Some("Screen capture failed")),
            (Status::Cancelled, None, Some("Screen capture failed")),
        ] {
            let result = complete(
                Some(Outcome {
                    termination_status,
                    ..status.into()
                }),
                screen_capture_failure,
            );
            match result {
                ActionResult::Failure { error } => {
                    assert_eq!(error.spec().code, ErrorCode::ScreenCaptureFailed);
                    assert_eq!(
                        Some(error.spec().diagnostic_message.as_str()),
                        expected_message
                    );
                }
                _ => {
                    assert_eq!(result, ActionResult::success());
                    assert_eq!(expected_message, None);
                }
            }
        }
    }

    #[test]
    fn native_apple_script_errors_preserve_the_number_and_redact_the_script_and_stderr() {
        let private_source = "owned private source";
        let private_detail = "owned private error detail";
        for (number, code, permission) in [
            (
                -1743,
                ErrorCode::PermissionDenied,
                Some(Permission::Automation),
            ),
            (-600, ErrorCode::AppleScriptFailed, None),
            (42, ErrorCode::AppleScriptFailed, None),
        ] {
            let source = format!("-- {private_source}\nerror \"{private_detail}\" number {number}");
            let control = Control::new().unwrap();
            let ActionResult::Failure { error } =
                perform_step(Some(&control), owned_script(source))
            else {
                panic!("expected a script failure");
            };
            let error = error.spec();
            assert_eq!(error.code, code);
            assert_eq!(error.permission, permission);
            assert_eq!(error.apple_script_error_number, Some(number));
            assert!(!error.diagnostic_message.contains(private_source));
            assert!(!error.diagnostic_message.contains(private_detail));
        }
    }

    #[test]
    fn cancelling_an_apple_script_reaps_its_process_before_returning() {
        let marker = "desktop-actions-owned-script-cancellation";
        let script = owned_script(format!("set ownedMarker to \"{marker}\"\ndelay 30"));
        let control = Control::new().unwrap();
        thread::scope(|scope| {
            let task = scope.spawn(|| perform_step(Some(&control), script));
            let pid = wait_for_owned_script(marker);
            let cancelled_at = Instant::now();
            control.cancel();
            let result = task.join().unwrap();
            let pid = pid.expect("owned script never started");
            assert!(pid > 0);
            assert!(matches!(result, ActionResult::Failure { .. }));
            assert!(cancelled_at.elapsed() < Duration::from_secs(2));
            // SAFETY: Signal 0 only checks the existence of the identified child.
            assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
            assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
        });
    }

    fn wait_for_owned_script(marker: &str) -> Option<libc::pid_t> {
        let parent_pid = std::process::id().to_string();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            let output = Command::new("/usr/bin/pgrep")
                .args(["-P", &parent_pid, "-f", marker])
                .output()
                .ok()?;
            match output.status.code() {
                Some(0) => return str::from_utf8(&output.stdout).ok()?.trim().parse().ok(),
                Some(1) => thread::sleep(Duration::from_millis(10)),
                _ => return None,
            }
        }
        None
    }
}
