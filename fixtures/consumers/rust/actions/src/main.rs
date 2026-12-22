use std::collections::BTreeSet;

use desktop_actions::{
    ActionInput, ActionKind, ActionRequest, DisplayArea, DisplayTarget, ENVELOPE_VERSION,
    ErrorCode, Method, Permission, PermissionHint, PermissionReason, Placement, PlacementRequest,
    Plan, Platform, Step, evaluate_text_input,
};
#[cfg(all(feature = "macos", not(target_os = "macos")))]
use desktop_actions_macos as _;
#[cfg(all(feature = "macos", target_os = "macos"))]
use desktop_actions_macos::{ActionRun, AdvanceOutcome, Dispatch, RunOutcome};
#[cfg(all(feature = "windows", not(windows)))]
use desktop_actions_windows as _;

fn main() {
    let request = PlacementRequest {
        placement: Placement::Fill {},
        display: DisplayTarget::Main {},
        area: DisplayArea::Visible,
        inset: 12.5,
    };
    let action = ActionRequest::new(
        ActionKind::WindowPlacement,
        Some(ActionInput::WindowPlacement(request)),
    )
    .expect("the WindowManagement placement request is valid");

    assert_eq!(ENVELOPE_VERSION, 1);
    let saved = br#"{
        "version": 1,
        "action": {
            "kind": "action.window.placement",
            "input": {
                "placement": {"kind": "fill"},
                "screen": {"kind": "main"},
                "area": "visible",
                "inset": 12.5
            }
        }
    }"#;
    assert_eq!(
        ActionRequest::decode_envelope(saved).expect("decode a saved v1 placement"),
        action
    );
    let restored = ActionRequest::decode_envelope(&action.encode_envelope())
        .expect("roundtrip the v1 placement");
    assert_eq!(restored, action);

    let step = Step {
        method: Method::WindowPlacement { request },
        is_fallback: false,
    };
    let macos = Plan::for_action(&restored, Platform::Macos);
    assert_eq!(macos.steps.as_slice(), std::slice::from_ref(&step));
    assert!(macos.metadata.is_executable);
    assert_eq!(
        macos.metadata.permissions.primary,
        BTreeSet::from([Permission::Accessibility])
    );
    assert!(macos.metadata.permissions.fallback.is_empty());
    assert_eq!(
        macos.metadata.hints,
        [PermissionHint {
            permission: Permission::Accessibility,
            reason: PermissionReason::AccessibilityWindowing,
        }]
    );

    let windows = Plan::for_action(&restored, Platform::Windows);
    assert_eq!(windows.steps.as_slice(), std::slice::from_ref(&step));
    assert!(windows.metadata.is_executable);
    assert!(windows.metadata.permissions.primary.is_empty());
    assert!(windows.metadata.permissions.fallback.is_empty());
    assert!(windows.metadata.hints.is_empty());

    assert_eq!(ErrorCode::AppleScriptFailed.as_str(), "apple-script-failed");

    let shortcuts = [String::from("Cafe\u{301}"), String::from("Café")];
    let draft = "  CAFE\u{301}  ";
    let evaluation = evaluate_text_input(
        ActionKind::RunShortcut,
        draft,
        Platform::Macos,
        shortcuts.iter().map(String::as_str),
        |_| unreachable!("a Shortcut does not look up a directory"),
    )
    .expect("evaluate a Shortcut draft");
    assert_eq!(evaluation.normalized_value, "CAFE\u{301}");
    assert_eq!(evaluation.confirmed_value, "Cafe\u{301}");
    assert!(evaluation.can_confirm);

    #[cfg(all(feature = "macos", target_os = "macos"))]
    {
        check_macos_invalid_input();
        check_window_placement_dispatch(&action, request);
        check_guarded_editing_dispatch();
        check_macos_hotkey_linkage();
        check_macos_key_display();
    }
    #[cfg(all(feature = "windows", windows))]
    check_windows_invalid_input();

    println!(
        "Desktop Actions consumer passed saved action round-trip, platform planning and text input evaluation."
    );
    #[cfg(any(
        all(feature = "macos", target_os = "macos"),
        all(feature = "windows", windows)
    ))]
    println!("Desktop Actions consumer passed native adapter outcome checks.");
}

#[cfg(all(feature = "macos", target_os = "macos"))]
fn check_macos_hotkey_linkage() {
    use desktop_actions_macos::{GlobalHotKey, GlobalHotKeyError};

    // Link registration and cleanup without acquiring a system-wide key binding.
    let register_and_release: fn(u32, u32) -> Result<(), GlobalHotKeyError> = |key, modifiers| {
        let hotkey = GlobalHotKey::register(key, modifiers, || {})?;
        drop(hotkey);
        Ok(())
    };
    std::hint::black_box(register_and_release);
}

#[cfg(all(feature = "macos", target_os = "macos"))]
fn check_macos_key_display() {
    // An isolated consumer may have no current keyboard layout.
    if let Some(label) = desktop_actions_macos::key_display_text(0x00) {
        assert!(!label.is_empty());
    }
}

#[cfg(all(feature = "macos", target_os = "macos"))]
fn check_macos_invalid_input() {
    use desktop_actions::{ActionResult, ExecutionError};

    let run = ActionRun::from_draft(
        br#"{"kind":"action.workspace.open-url","input":"invalid URL"}"#,
        Platform::Macos,
    );
    let rejected = run.advance(0, AdvanceOutcome::Begin).unwrap().unwrap();
    assert_eq!(rejected.dispatch, Dispatch::Host);
    assert_eq!(rejected.prerequisites, [None; 3]);
    assert!(matches!(run.outcome(), Err(ExecutionError::NotFinished)));
    assert!(
        run.advance(rejected.id, AdvanceOutcome::Commit)
            .unwrap()
            .is_none()
    );
    let outcome: RunOutcome = run.outcome().unwrap();
    assert!(matches!(
        &outcome.final_result,
        ActionResult::Failure { error } if error.spec().code == ErrorCode::InvalidInput
    ));
    assert!(!outcome.notify_automation_denied);
    assert_eq!(outcome.automation_error_number, None);
    let report = run.report().unwrap();
    assert_eq!(&outcome.final_result, report.outcome.final_result());
}

#[cfg(all(feature = "windows", windows))]
fn check_windows_invalid_input() {
    use desktop_actions::ActionResult;
    use desktop_actions_windows::execute;
    use std::sync::atomic::AtomicBool;

    // The relative path and embedded null both prevent opening a folder.
    let action = ActionRequest::new(
        ActionKind::OpenFolder,
        Some(ActionInput::String("\0invalid-folder".into())),
    )
    .expect("the folder input has the required shape");
    let report = execute(&action, &AtomicBool::new(false)).expect("report the invalid folder path");
    assert!(matches!(
        report.final_result(),
        ActionResult::Failure { error } if error.spec().code == ErrorCode::InvalidInput
    ));
    assert!(execute(&action, &AtomicBool::new(true)).is_none());
}

#[cfg(all(feature = "macos", target_os = "macos"))]
fn check_window_placement_dispatch(action: &ActionRequest, request: PlacementRequest) {
    use desktop_actions::{ActionResult, MacosPrerequisite, SkipReason};
    use desktop_actions_macos::DispatchError;

    let run = ActionRun::for_action(action, Platform::Macos);
    let step = run.advance(0, AdvanceOutcome::Begin).unwrap().unwrap();
    assert_eq!(step.dispatch, Dispatch::MainThread);
    assert_eq!(
        step.prerequisites,
        [Some(MacosPrerequisite::Accessibility), None, None]
    );

    let off_main = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                run.perform_step_with_window_placement(step.id, None, |_, _| {
                    unreachable!("the placement requires the main thread")
                })
            })
            .join()
            .unwrap()
    });
    assert!(matches!(off_main, Err(DispatchError::Unavailable(_))));

    let unavailable = ActionResult::Skipped {
        skip_reason: SkipReason::NoFocusedWindow,
    };
    run.perform_step_with_window_placement(step.id, None, |_, planned| {
        assert_eq!(*planned, request);
        unavailable.clone()
    })
    .unwrap();
    assert!(
        run.advance(step.id, AdvanceOutcome::Commit)
            .unwrap()
            .is_none()
    );
    assert_eq!(run.report().unwrap().outcome.final_result(), &unavailable);
}

#[cfg(all(feature = "macos", target_os = "macos"))]
fn check_guarded_editing_dispatch() {
    use desktop_actions::{ActionResult, MacosPrerequisite};
    use desktop_actions_macos::DispatchError;
    use std::cell::Cell;

    let run = ActionRun::from_draft(br#"{"kind":"action.editing.copy"}"#, Platform::Macos);
    let step = run.advance(0, AdvanceOutcome::Begin).unwrap().unwrap();
    assert_eq!(step.dispatch, Dispatch::Editing);
    assert_eq!(
        step.prerequisites,
        [Some(MacosPrerequisite::SyntheticKeyEvents), None, None]
    );
    assert_eq!(
        run.perform_step(step.id, None),
        Err(DispatchError::InvalidStep)
    );

    let checked = Cell::new(false);
    let cancel = || {
        checked.set(true);
        false
    };
    run.perform_step_with_window_placement(step.id, Some(&cancel), |_, _| {
        unreachable!("an editing instruction uses the editing adapter")
    })
    .unwrap();
    assert!(checked.get());
    assert!(
        run.advance(step.id, AdvanceOutcome::Commit)
            .unwrap()
            .is_none()
    );
    let report = run.report().unwrap();
    assert!(matches!(
        report.outcome.final_result(),
        ActionResult::Failure { error } if error.spec().code == ErrorCode::InternalError
    ));
}
