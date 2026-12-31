use super::*;
use desktop_actions::{ActionInput, ActionKind, ActionRequest, ActionResult, ErrorCode};
use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{self, BufReader},
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt},
    process::Child,
    ptr::{NonNull, null_mut},
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant},
};
use window_management::windows::{self as wm, WindowIdentity, WindowState};
use window_management::{
    CycleDirection, DisplayArea, DisplayFallback, DisplayTarget, MoveRequest, Placement,
    PlacementRequest, Rect, WindowFilter, placement_frame,
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, RECT},
        System::Com::CoTaskMemFree,
        UI::{
            Input::KeyboardAndMouse::GetAsyncKeyState,
            Shell::{KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath},
            WindowsAndMessaging::{
                GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowTextW,
                GetWindowThreadProcessId, IsIconic, IsWindowVisible,
            },
        },
    },
    core::GUID,
};

const SHELL_INTERACTION: Duration = Duration::from_secs(1);

pub(super) fn observe(
    identity: WindowIdentity,
    stage: &str,
    cycle: Option<usize>,
    elapsed: Option<f64>,
    foreground: Option<HWND>,
) -> serde_json::Value {
    let foreground = foreground.unwrap_or_else(|| unsafe { GetForegroundWindow() });
    let mut process = 0;
    let mut class = [0; 256];
    let mut title = [0; 1024];
    let mut rect = RECT::default();
    // Query failures leave the corresponding diagnostics empty.
    let (thread, class_length, title_length, has_rect, visible, minimized, left_win, right_win, d) = unsafe {
        (
            GetWindowThreadProcessId(foreground, &mut process),
            GetClassNameW(foreground, class.as_mut_ptr(), class.len() as i32),
            GetWindowTextW(foreground, title.as_mut_ptr(), title.len() as i32),
            GetWindowRect(foreground, &mut rect) != 0,
            IsWindowVisible(foreground) != 0,
            IsIconic(identity.handle as usize as HWND) != 0,
            GetAsyncKeyState(0x5b),
            GetAsyncKeyState(0x5c),
            GetAsyncKeyState(0x44),
        )
    };
    serde_json::json!({
        "stage": stage, "cycle": cycle, "elapsedMilliseconds": elapsed,
        "nativeMinimized": minimized,
        "foreground": foreground as isize,
        "foregroundProcess": process, "foregroundThread": thread,
        "foregroundTitle": String::from_utf16_lossy(&title[..title_length.max(0) as usize]),
        "foregroundClass": String::from_utf16_lossy(&class[..class_length.max(0) as usize]),
        "foregroundVisible": visible,
        "foregroundRect": has_rect.then(|| serde_json::json!({
            "left": rect.left, "top": rect.top, "right": rect.right, "bottom": rect.bottom
        })),
        "leftWin": left_win, "rightWin": right_win, "dKey": d
    })
}

fn cycle_desktop(context: &Context, identity: WindowIdentity, cycle: usize) -> Result<()> {
    let start = Instant::now();
    let elapsed = || start.elapsed().as_secs_f64() * 1_000.0;
    let observe_stage =
        |stage, foreground| observe(identity, stage, Some(cycle), Some(elapsed()), foreground);
    let mut show_result = None;
    let mut restore_result = None;
    let mut foreground_changes = Vec::new();
    let mut omitted_changes = 0;
    let result: Result<()> = (|| {
        context
            .shell_transitions
            .borrow_mut()
            .push(observe_stage("before-show", None));
        let show = context.action("action.system.show-desktop", None)?;
        show_result = Some(serde_json::to_value(show.final_result())?);
        require(
            matches!(show.final_result(), ActionResult::Success {}),
            "Show desktop request failed.",
        )?;
        wait(
            || wm::window(identity).is_ok_and(|window| window.minimized),
            "native Show Desktop hid the owned window",
        )?;
        thread::sleep(SHELL_INTERACTION);
        context
            .shell_transitions
            .borrow_mut()
            .push(observe_stage("before-restore", None));
        let restore = context.action("action.system.show-desktop", None)?;
        restore_result = Some(serde_json::to_value(restore.final_result())?);
        require(
            matches!(restore.final_result(), ActionResult::Success {}),
            "Show desktop restoration request failed.",
        )?;
        context
            .shell_transitions
            .borrow_mut()
            .push(observe_stage("restore-input-accepted", None));
        let mut previous = unsafe { GetForegroundWindow() };
        wait(
            || {
                let foreground = unsafe { GetForegroundWindow() };
                if foreground != previous {
                    previous = foreground;
                    if foreground_changes.len() < 64 {
                        foreground_changes.push(observe_stage(
                            "restore-foreground-changed",
                            Some(foreground),
                        ));
                    } else {
                        omitted_changes += 1;
                    }
                }
                wm::window(identity).is_ok_and(|window| !window.minimized)
            },
            "owned window restored by Show Desktop",
        )?;
        thread::sleep(SHELL_INTERACTION);
        Ok(())
    })();
    // Capture the observations before recovering the owned target. Never repeat
    // a global toggle merely because the observation failed.
    let before_recovery = observe_stage("before-recovery", None);
    context
        .shell_transitions
        .borrow_mut()
        .push(serde_json::json!({
            "stage": "cycle-before-recovery", "cycle": cycle, "elapsedMilliseconds": elapsed(),
            "showFinalResult": show_result, "restoreFinalResult": restore_result,
            "beforeRecovery": before_recovery, "foregroundChanges": foreground_changes,
            "omittedForegroundChanges": omitted_changes
        }));
    let recover = restore_owned_window(identity);
    result.and(recover)
}

fn restore_owned_window(identity: WindowIdentity) -> Result<()> {
    if wm::window(identity)?.minimized {
        wm::set_state(identity, WindowState::Normal)?;
    }
    Ok(())
}

fn screenshot_directory() -> Result<PathBuf> {
    let id = GUID::from_u128(0xb7bede81_df94_4682_a7d8_57a52620b86f);
    let mut path = null_mut();
    let result =
        unsafe { SHGetKnownFolderPath(&id, KF_FLAG_DONT_VERIFY as u32, null_mut(), &mut path) };
    let path = NonNull::new(path).ok_or("Screenshots known folder is unavailable.")?;
    if result < 0 {
        unsafe { CoTaskMemFree(path.as_ptr().cast()) };
        return Err(format!("Cannot query the Screenshots folder (HRESULT {result:#x}).").into());
    }
    // The successful Shell API returns a zero-terminated, task-allocated UTF-16 path.
    let path = unsafe {
        let length = (0..)
            .take_while(|index| *path.as_ptr().add(*index) != 0)
            .count();
        let value = OsString::from_wide(std::slice::from_raw_parts(path.as_ptr(), length));
        CoTaskMemFree(path.as_ptr().cast());
        PathBuf::from(value)
    };
    Ok(path)
}

fn screenshots(folder: &Path) -> io::Result<Vec<PathBuf>> {
    match fs::read_dir(folder) {
        Ok(entries) => entries
            .filter_map(|entry| match entry {
                Ok(entry)
                    if entry
                        .path()
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("png")) =>
                {
                    Some(Ok(entry.path()))
                }
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            })
            .collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn decodable_screenshot(path: &Path) -> Option<()> {
    // An exclusively opened complete PNG distinguishes the Shell result from a
    // file that is still being written, or a newly created but unreadable file.
    let file = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .ok()?;
    let mut reader = png::Decoder::new(BufReader::new(file)).read_info().ok()?;
    let size = reader.output_buffer_size()?;
    if size > 64 * 1024 * 1024 {
        return None;
    }
    let frame = reader.next_frame(&mut vec![0; size]).ok()?;
    (frame.width > 0 && frame.height > 0).then_some(())
}

fn check_screenshot(context: &Context, identity: WindowIdentity) -> Result<()> {
    let folder = screenshot_directory()?;
    let previous = screenshots(&folder)?;
    keyboard::execute_on_edit(context, identity, "action.system.capture-screen-full", None)?;
    let mut screenshot = None;
    let observed = wait(
        || {
            let Ok(paths) = screenshots(&folder) else {
                return false;
            };
            screenshot = paths.into_iter().find(|path| {
                !previous.iter().any(|old| {
                    old.to_string_lossy()
                        .eq_ignore_ascii_case(&path.to_string_lossy())
                }) && decodable_screenshot(path).is_some()
            });
            screenshot.is_some()
        },
        "Windows saved a decodable full-screen image in its known folder",
    );
    let cleanup = if let Some(path) = screenshot {
        wait(
            || match fs::remove_file(&path) {
                Ok(()) => true,
                Err(error) => error.kind() == io::ErrorKind::NotFound,
            },
            "owned screenshot cleanup",
        )
    } else {
        Ok(())
    };
    observed.and(cleanup)?;
    context
        .step("full-screen capture saved a new image in the configured Windows Screenshots folder");
    Ok(())
}

fn nearly(actual: Rect, expected: Rect) -> bool {
    [
        actual.x - expected.x,
        actual.y - expected.y,
        actual.width - expected.width,
        actual.height - expected.height,
    ]
    .into_iter()
    .all(|difference| difference.abs() <= 1.0)
}

pub(super) fn desktop_and_placement(context: &Context, identity: WindowIdentity) -> Result<usize> {
    context.focus(identity)?;
    let before = context.snapshot()?.keys.len();
    // User-paced Shell interactions. Neither accepted input nor an iconic
    // window is an animation-completion signal.
    thread::sleep(SHELL_INTERACTION);
    for cycle in 1..=3 {
        cycle_desktop(context, identity, cycle)?;
    }
    require(
        context.snapshot()?.keys.len() == before,
        "Native desktop toggling injected input into the owned target.",
    )?;
    context.step("three user-paced Show Desktop hide/restore cycles observed at a one-second interaction cadence; animation settings unchanged");

    check_screenshot(context, identity)?;

    context.focus(identity)?;
    let screens = wm::displays()?;
    let original = wm::window(identity)?.frame;
    let placement = PlacementRequest {
        placement: Placement::Grid {
            columns: 2,
            rows: 1,
            column: 0,
            row: 0,
            column_span: 1,
            row_span: 1,
        },
        display: DisplayTarget::ContainingWindow {},
        area: DisplayArea::Visible,
        inset: 6.0,
    };
    let expected = placement_frame(placement, original, &screens, DisplayFallback::None)
        .ok_or("Missing placement display.")?;
    context.require_foreground(identity)?;
    let applied = context.request(ActionRequest::new(
        ActionKind::WindowPlacement,
        Some(ActionInput::WindowPlacement(placement)),
    )?)?;
    let placed = wm::window(identity)?.frame;
    require(
        matches!(applied.final_result(), ActionResult::Success {}) && nearly(placed, expected),
        "Window action did not use shared native resolution.",
    )?;

    context.require_foreground(identity)?;
    let missing = context.request(ActionRequest::new(
        ActionKind::WindowPlacement,
        Some(ActionInput::WindowPlacement(PlacementRequest {
            placement: Placement::Fill {},
            display: DisplayTarget::DisplayIdentifier {
                display_identifier: u64::MAX,
            },
            inset: 0.0,
            ..placement
        })),
    )?)?;
    require(
        matches!(missing.final_result(), ActionResult::Failure { error } if error.spec().code == ErrorCode::NotFound)
            && wm::window(identity)?.frame == placed,
        "Missing display changed the focused window.",
    )?;
    context.require_foreground(identity)?;
    let movement = context.request(ActionRequest::new(
        ActionKind::WindowMove,
        Some(ActionInput::WindowMove(MoveRequest {
            direction: CycleDirection::Next,
            preserves_relative_position: true,
        })),
    )?)?;
    require(
        matches!(movement.final_result(), ActionResult::Success {}),
        "Window movement action failed.",
    )?;
    context.step("window placement/movement delegates to WindowManagement; missing target reports failure without movement");

    keyboard::execute_on_edit(context, identity, "action.window.minimize", None)?;
    let minimized = wait(
        || wm::window(identity).is_ok_and(|window| window.minimized),
        "owned focused-window minimization",
    );
    let restored = restore_owned_window(identity);
    minimized.and(restored)?;
    wait(
        || wm::window(identity).is_ok_and(|window| !window.minimized),
        "owned minimize fixture recovery",
    )?;
    context.focus(identity)?;
    context.step("focused-window minimization observed, then owned target restored without an automatic action retry");
    Ok(screens.len())
}

pub(super) fn close_windows(
    context: &Context,
    identity: WindowIdentity,
    child: &mut Child,
) -> Result<()> {
    keyboard::execute_on_edit(
        context,
        identity,
        "action.keyboard.shortcut",
        Some("ctrl+n"),
    )?;
    wait(
        || {
            context
                .snapshot()
                .is_ok_and(|snapshot| snapshot.close_window != 0)
        },
        "owned secondary window",
    )?;
    let filter = WindowFilter {
        included_window_identifiers: [context.snapshot()?.close_window as u64].into(),
        ..Default::default()
    };
    let candidates = wm::windows_matching(None, Some(&filter), false)?;
    let [secondary] = candidates.as_slice() else {
        return Err("Expected exactly one visible owned secondary window.".into());
    };
    require(
        secondary.identity.process == identity.process,
        "Secondary window must share the owned process.",
    )?;
    let preserved_text = context.snapshot()?.text;

    context.focus(identity)?;
    let captured =
        ForegroundTarget::capture().ok_or("Cannot capture the owned foreground window.")?;
    context.require_foreground(identity)?;
    context.focus(secondary.identity)?;
    let stale = context.target_action(&captured, "action.window.close", None)?;
    require(
        matches!(stale.final_result(), ActionResult::Failure { error } if error.spec().code == ErrorCode::NativeFailed),
        "A different window in the same process was treated as the captured target.",
    )?;
    require(
        context.snapshot()?.close_requests == 0 && child.try_wait()?.is_none(),
        "A stale target requested a close.",
    )?;

    context.focus(secondary.identity)?;
    let captured =
        ForegroundTarget::capture().ok_or("Cannot capture the owned secondary window.")?;
    context.require_foreground(secondary.identity)?;
    let close_request = ActionRequest::new(ActionKind::CloseForegroundWindow, None)?;
    // Transfer the target into the queued operation and release the caller's copy.
    let queued = captured.clone();
    drop(captured);
    let refused = thread::spawn(move || queued.execute(&close_request, &AtomicBool::new(false)))
        .join()
        .map_err(|_| "The owned close request worker panicked.")?
        .ok_or("The owned close request did not return a result.")?;
    require(
        matches!(refused.final_result(), ActionResult::Success {}),
        "Native close request was not accepted.",
    )?;
    wait(
        || {
            context
                .snapshot()
                .is_ok_and(|snapshot| snapshot.close_requests == 1)
        },
        "owned close refusal",
    )?;
    require(
        child.try_wait()?.is_none()
            && wm::window(secondary.identity)?.identity == secondary.identity,
        "Refused close must leave its window and process alive.",
    )?;
    require(
        context.snapshot()?.text == preserved_text,
        "Refused close changed owned input.",
    )?;
    context.focus(secondary.identity)?;
    context.effect("action.window.close", None)?;
    wait(
        || {
            wm::windows_matching(None, Some(&filter), false).is_ok_and(|windows| {
                windows
                    .iter()
                    .all(|window| window.identity != secondary.identity)
            })
        },
        "owned secondary close",
    )?;
    require(
        child.try_wait()?.is_none() && wm::window(identity)?.identity == identity,
        "Single-window close must leave the sibling window and process alive.",
    )?;
    require(
        context.snapshot()?.text == preserved_text,
        "Single-window close changed sibling input.",
    )?;
    context.step("captured target rejected the sibling window and a guarded run kept its own snapshot; ordinary close preserved the sibling window");

    context.focus(identity)?;
    context.capture(identity, &context.output.join("owned-input-target.png"))?;
    context.require_foreground(identity)?;
    context.effect("action.window.close", None)?;
    let mut status = None;
    wait(
        || {
            status = child.try_wait().ok().flatten();
            status.is_some()
        },
        "owned foreground close",
    )?;
    require(
        status.is_some_and(|status| status.success()),
        "Owned foreground close was not observed.",
    )?;
    context.step("foreground window close is an ordinary native request; application-wide quit is unavailable on Windows");
    Ok(())
}
