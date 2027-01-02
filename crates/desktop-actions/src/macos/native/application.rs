use crate::macos::failure;
use crate::{ActionResult, ErrorCode, SkipReason};
use desktop_applications::macos::{
    APPLICATION_DIRECTORIES, ApplicationControl, ControlError, NSURL, NSWorkspace,
    NSWorkspaceOpenConfiguration, OpeningError, OpeningSource, OpeningTarget, control_application,
    frontmost_application, request_opening, resolve_opening,
    running_applications_with_bundle_identifier,
};
use objc2::MainThreadMarker;
use objc2_foundation::NSString;

pub(super) fn control_frontmost(
    main: MainThreadMarker,
    command: ApplicationControl,
    mut check: impl FnMut() -> bool,
) -> ActionResult {
    if !check() {
        return control_failure(command);
    }
    let workspace = NSWorkspace::sharedWorkspace();
    let Some(application) = frontmost_application(&workspace) else {
        return control_result(command, None);
    };
    if !check() {
        return control_failure(command);
    }
    control_result(
        command,
        Some(control_application(main, (&application).into(), command)),
    )
}

fn control_result(
    command: ApplicationControl,
    result: Option<Result<(), ControlError>>,
) -> ActionResult {
    match result {
        Some(Ok(())) => ActionResult::success(),
        Some(Err(_)) => control_failure(command),
        None => ActionResult::Skipped {
            skip_reason: SkipReason::NoFrontmostApplication,
        },
    }
}

fn control_failure(command: ApplicationControl) -> ActionResult {
    let message = match command {
        ApplicationControl::Hide => "Failed to hide frontmost application",
        ApplicationControl::Terminate => "Failed to terminate frontmost application",
        _ => unreachable!("only hide and graceful quit are admitted"),
    };
    failure(ErrorCode::InternalError, message, None)
}

pub(crate) fn launch(
    main: MainThreadMarker,
    value: &str,
    is_cancelled: impl Fn() -> bool,
    complete: impl Fn(ActionResult) + Send + Sync + 'static,
) -> bool {
    let workspace = NSWorkspace::sharedWorkspace();
    let opening = resolve_opening(
        main,
        &workspace,
        OpeningTarget::Launch {
            target: value,
            search_directories: APPLICATION_DIRECTORIES,
        },
        &is_cancelled,
    );
    if is_cancelled() || matches!(opening, Err(OpeningError::Cancelled)) {
        return false;
    }
    match opening {
        Ok(opening) => {
            let source = opening.source();
            request_opening(
                main,
                &workspace,
                opening.url(),
                opening.configuration(),
                move |result| {
                    complete(if result.is_ok() {
                        ActionResult::success()
                    } else {
                        opening_rejected(source)
                    });
                },
            );
        }
        Err(error) => complete(resolution_failed(error)),
    }
    true
}

pub(crate) fn system_events_is_running() -> bool {
    !running_applications_with_bundle_identifier("com.apple.systemevents").is_empty()
}

pub(crate) fn launch_system_events(
    main: MainThreadMarker,
    is_cancelled: impl Fn() -> bool,
    complete: impl Fn() + Send + Sync + 'static,
) -> bool {
    let workspace = NSWorkspace::sharedWorkspace();
    let url = NSURL::fileURLWithPath_isDirectory(
        &NSString::from_str("/System/Library/CoreServices/System Events.app"),
        true,
    );
    let configuration = NSWorkspaceOpenConfiguration::configuration();
    configuration.setActivates(false);
    let opening = resolve_opening(
        main,
        &workspace,
        OpeningTarget::Bundle {
            url: &url,
            expected_identifier: None,
            configuration: &configuration,
        },
        &is_cancelled,
    );
    if is_cancelled() || matches!(opening, Err(OpeningError::Cancelled)) {
        return false;
    }
    match opening {
        Ok(opening) => request_opening(
            main,
            &workspace,
            opening.url(),
            opening.configuration(),
            move |_| complete(),
        ),
        Err(_) => complete(),
    }
    true
}

fn resolution_failed(error: OpeningError) -> ActionResult {
    use OpeningError::*;

    match error {
        Cancelled => unreachable!("cancellation leaves the action pending"),
        InvalidPath => failure(
            ErrorCode::InvalidInput,
            "Application path must point to an .app bundle",
            None,
        ),
        PathNotFound => failure(ErrorCode::NotFound, "Application path does not exist", None),
        Bundle(_) | Unresolved => {
            failure(ErrorCode::NotFound, "Unable to resolve application", None)
        }
        Registered(_) => opening_rejected(OpeningSource::Registered),
        ExplicitPath(_) => opening_rejected(OpeningSource::ExplicitPath),
        Named(_) => opening_rejected(OpeningSource::Named),
        _ => failure(ErrorCode::OpenFailed, "Failed to launch application", None),
    }
}

fn opening_rejected(source: OpeningSource) -> ActionResult {
    let message = match source {
        OpeningSource::ExplicitPath => "Failed to launch application at path",
        OpeningSource::Named => "Failed to launch application by name",
        OpeningSource::Registered => "Failed to launch application by bundle identifier",
        OpeningSource::Bundle => {
            return failure(ErrorCode::NotFound, "Unable to resolve application", None);
        }
    };
    failure(ErrorCode::OpenFailed, message, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn application_control_outcomes_preserve_the_skip_and_command_diagnostics() {
        for (command, message) in [
            (
                ApplicationControl::Hide,
                "Failed to hide frontmost application",
            ),
            (
                ApplicationControl::Terminate,
                "Failed to terminate frontmost application",
            ),
        ] {
            assert_eq!(
                control_result(command, None),
                ActionResult::Skipped {
                    skip_reason: SkipReason::NoFrontmostApplication
                }
            );
            assert_eq!(
                control_result(command, Some(Ok(()))),
                ActionResult::success()
            );
            assert_eq!(
                control_result(command, Some(Err(ControlError::RequestRejected))),
                failure(ErrorCode::InternalError, message, None)
            );
        }
    }

    #[test]
    fn launch_preserves_the_lookup_that_failed_opening() {
        use OpeningSource as Source;

        for (source, message) in [
            (Source::ExplicitPath, "Failed to launch application at path"),
            (Source::Named, "Failed to launch application by name"),
            (
                Source::Registered,
                "Failed to launch application by bundle identifier",
            ),
        ] {
            assert_eq!(
                opening_rejected(source),
                failure(ErrorCode::OpenFailed, message, None)
            );
        }
        assert_eq!(
            resolution_failed(OpeningError::Unresolved),
            failure(ErrorCode::NotFound, "Unable to resolve application", None)
        );
    }
}
