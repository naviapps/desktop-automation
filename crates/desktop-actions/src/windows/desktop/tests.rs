use super::*;
use std::cell::Cell;

fn identity() -> windowing::WindowIdentity {
    windowing::WindowIdentity {
        handle: 1,
        process: 2,
        thread: 3,
    }
}

#[test]
fn cancellation_during_foreground_query_skips_the_effect() {
    let cancelled = AtomicBool::new(false);
    let result = foreground_window_effect(
        &cancelled,
        || {
            cancelled.store(true, Ordering::Release);
            Ok(identity())
        },
        |_| panic!("A cancelled query must never apply a window effect"),
    );
    assert_eq!(result, cancelled_failure());
}

#[test]
fn an_observed_identity_is_used_without_loading_window_metadata() {
    let result = foreground_window_effect(
        &AtomicBool::new(false),
        || Ok(identity()),
        |window| {
            assert_eq!(window, identity());
            ActionResult::success()
        },
    );
    assert_eq!(result, ActionResult::success());
}

#[test]
fn absent_and_replaced_foreground_windows_never_receive_an_effect() {
    for (error, expected) in [
        (
            windowing::Error::Unavailable,
            ActionResult::Skipped {
                skip_reason: SkipReason::NoFocusedWindow,
            },
        ),
        (
            windowing::Error::TargetChanged,
            window_failure(windowing::Error::TargetChanged),
        ),
    ] {
        assert_eq!(
            foreground_window_effect(
                &AtomicBool::new(false),
                || Err(error),
                |_| panic!("A failed query must never apply a window effect"),
            ),
            expected,
        );
    }
}

#[test]
fn cancellation_takes_precedence_over_a_query_error() {
    for error in [windowing::Error::Unavailable, windowing::Error::Native(5)] {
        let cancelled = AtomicBool::new(false);
        let result = foreground_window_effect(
            &cancelled,
            || {
                cancelled.store(true, Ordering::Release);
                Err(error)
            },
            |_| panic!("A failed query must never apply a window effect"),
        );
        assert_eq!(result, cancelled_failure());
    }
}

fn application() -> ApplicationSnapshot {
    use desktop_applications::{ApplicationIdentifier, IdentifierKind, ProcessIdentity};
    ApplicationSnapshot {
        identity: ProcessIdentity {
            process_id: identity().process,
            start_time: 100,
        },
        identifier: Some(ApplicationIdentifier {
            kind: IdentifierKind::Executable,
            value: "C:\\fixture.exe".into(),
        }),
        display_name: None,
        terminated: false,
    }
}

#[test]
fn queued_target_rejects_replaced_handle_process_and_thread_before_an_effect() {
    let application = application();
    let window = identity();
    for changed in [
        Err(windowing::Error::Unavailable),
        Ok(windowing::WindowIdentity {
            handle: 4,
            ..window
        }),
        Ok(windowing::WindowIdentity {
            process: 4,
            ..window
        }),
        Ok(windowing::WindowIdentity {
            thread: 4,
            ..window
        }),
    ] {
        let result = check_target_with(
            &AtomicBool::new(false),
            Target {
                application: &application,
                window,
            },
            || changed,
            |_| panic!("Mismatched foreground must not query process metadata"),
        );
        assert_eq!(result, Err(target_changed()));
    }
}

#[test]
fn process_lookup_cannot_silently_retarget_a_queued_effect() {
    let application = application();
    let window = identity();
    let samples = Cell::new(0);
    let result = check_target_with(
        &AtomicBool::new(false),
        Target {
            application: &application,
            window,
        },
        || {
            samples.set(samples.get() + 1);
            Ok(if samples.get() == 1 {
                window
            } else {
                windowing::WindowIdentity {
                    handle: 4,
                    ..window
                }
            })
        },
        |pid| {
            assert_eq!(pid, application.identity.process_id);
            Ok(application.clone())
        },
    );
    assert_eq!(result, Err(target_changed()));
    assert_eq!(samples.get(), 2);
}

#[test]
fn target_guard_preserves_cancellation_over_lookup_and_identity_failures() {
    let application = application();
    let cancelled = AtomicBool::new(false);
    let result = check_target_with(
        &cancelled,
        Target {
            application: &application,
            window: identity(),
        },
        || {
            cancelled.store(true, Ordering::Release);
            Err(windowing::Error::Unavailable)
        },
        |_| panic!("Cancelled foreground must not query process metadata"),
    );
    assert_eq!(result, Err(cancelled_failure()));
}

#[test]
fn target_guard_preserves_cancellation_over_process_lookup_error() {
    let application = application();
    let cancelled = AtomicBool::new(false);
    let result = check_target_with(
        &cancelled,
        Target {
            application: &application,
            window: identity(),
        },
        || Ok(identity()),
        |_| {
            cancelled.store(true, Ordering::Release);
            Err(applications::Error::Native(5))
        },
    );
    assert_eq!(result, Err(cancelled_failure()));
}

#[test]
fn folder_lookup_distinguishes_access_denied_from_a_missing_path() {
    assert_eq!(
        folder_metadata_failure(std::io::Error::from_raw_os_error(
            ERROR_ACCESS_DENIED as i32
        )),
        native_failure("Cannot inspect folder", ERROR_ACCESS_DENIED)
    );
    assert_eq!(
        folder_metadata_failure(std::io::Error::from_raw_os_error(
            ERROR_PATH_NOT_FOUND as i32
        )),
        failure(ErrorCode::NotFound, "Folder does not exist", None)
    );
}
