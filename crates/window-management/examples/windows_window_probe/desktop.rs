use serde::Deserialize;
use serde_json::json;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{self, Child, Command};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use std::{env, fs, io, thread};
use window_management::windows::{self as native, Error, WindowIdentity, WindowState};
use window_management::{
    CycleDirection, DisplayArea, DisplayFallback, DisplayTarget, MoveRequest, Placement,
    PlacementRequest, Rect, WindowFilter, move_frame,
};
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
    System::{LibraryLoader::GetModuleHandleW, Threading::CREATE_NO_WINDOW},
    UI::{HiDpi::*, WindowsAndMessaging::*},
};
use windows_sys::w;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const TITLE: &str = "WindowManagement acceptance — λ 日本";
const TIMEOUT: Duration = Duration::from_secs(10);

fn wait_for<T>(stage: &str, mut sample: impl FnMut() -> Result<Option<T>>) -> Result<T> {
    let start = Instant::now();
    loop {
        if let Some(value) = sample()? {
            return Ok(value);
        }
        if start.elapsed() >= TIMEOUT {
            return Err(io::Error::new(io::ErrorKind::TimedOut, stage).into());
        }
        thread::sleep(Duration::from_millis(25));
    }
}

struct OwnedChild(Child);

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let result = self
                .0
                .kill()
                .map_err(Into::into)
                .and_then(|()| wait_for("wait for owned cleanup", || Ok(self.0.try_wait()?)));
            if let Err(error) = result {
                eprintln!("Owned target cleanup failed: {error}");
            }
        }
    }
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("Owned control-file cleanup failed: {error}");
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Ready {
    handle: u64,
    child: u64,
    process: u32,
    thread: u32,
}

fn handle(identity: WindowIdentity) -> HWND {
    identity.handle as usize as HWND
}

fn identify(window: HWND) -> WindowIdentity {
    let mut process = 0;
    let thread = unsafe { GetWindowThreadProcessId(window, &mut process) };
    WindowIdentity {
        handle: window as usize as u64,
        process,
        thread,
    }
}

fn visible(identity: WindowIdentity) -> Result<bool> {
    Ok(native::windows()?
        .iter()
        .any(|window| window.identity == identity))
}

fn cloaked(identity: WindowIdentity) -> Result<bool> {
    let mut value = 0_u32;
    let code = unsafe {
        DwmGetWindowAttribute(
            handle(identity),
            DWMWA_CLOAKED as u32,
            (&raw mut value).cast(),
            size_of::<u32>() as u32,
        )
    };
    assert_eq!(code, 0, "Read owned DWM cloak");
    Ok(value != 0)
}

fn check_filters(identity: WindowIdentity) -> Result<()> {
    let mut filter = WindowFilter {
        included_owner_process_identifiers: [i64::from(identity.process)].into(),
        included_window_identifiers: [identity.handle].into(),
        ..Default::default()
    };
    let query = |filter: &WindowFilter, defer| -> Result<Vec<_>> {
        Ok(native::windows_matching(None, Some(filter), defer)?
            .into_iter()
            .map(|window| window.identity)
            .collect())
    };
    assert_eq!(query(&filter, false)?, [identity]);

    let application = "example.fixture.日本";
    let pid = identity.process.into();
    filter
        .included_owner_application_identifiers
        .insert(application.into());
    assert_eq!(query(&filter, true)?, [identity]);
    assert!(query(&filter, false)?.is_empty());
    assert!(filter.includes(identity.handle, pid, Some(application)));
    assert!(!filter.includes(identity.handle, pid, None));
    filter.included_owner_application_identifiers.clear();

    filter
        .excluded_owner_application_identifiers
        .insert(application.into());
    assert_eq!(query(&filter, false)?, [identity]);
    assert!(filter.includes(identity.handle, pid, None));
    assert!(!filter.includes(identity.handle, pid, Some(application)));
    filter.excluded_window_identifiers.insert(identity.handle);
    assert!(query(&filter, true)?.is_empty());
    Ok(())
}

struct Probe {
    window: HWND,
    dpi: DPI_AWARENESS_CONTEXT,
}

impl Probe {
    fn show(frame: Rect) -> Result<Self> {
        let dpi =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if dpi.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let mut probe = Self {
            window: null_mut(),
            dpi,
        };
        let class = w!("WindowManagement.OwnedHitProbe");
        let instance = unsafe { GetModuleHandleW(null()) };
        let class_info = WNDCLASSW {
            lpfnWndProc: Some(DefWindowProcW),
            hInstance: instance,
            lpszClassName: class,
            ..Default::default()
        };
        if instance.is_null() || unsafe { RegisterClassW(&class_info) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        probe.window = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                class,
                w!("Owned hit-test probe"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            )
        };
        if probe.window.is_null()
            || unsafe {
                SetWindowPos(
                    probe.window,
                    HWND_TOPMOST,
                    frame.x as i32 + 96,
                    frame.y as i32 + 96,
                    128,
                    96,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )
            } == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        Ok(probe)
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        unsafe {
            if !self.window.is_null() {
                DestroyWindow(self.window);
            }
            SetThreadDpiAwarenessContext(self.dpi);
        }
    }
}

fn check_hits(background: WindowIdentity, frame: Rect, owned_foreground: bool) -> Result<()> {
    let assert_foreground = || {
        if owned_foreground {
            assert_eq!(unsafe { GetForegroundWindow() }, handle(background));
        }
    };
    assert_foreground();
    let probe = Probe::show(frame)?;
    assert_foreground();
    let identity = identify(probe.window);
    assert_eq!(identity.process, process::id());
    assert_ne!(identity.thread, 0);
    let bounds = native::window(identity)?.frame;
    let edge = bounds.x + bounds.width;
    let y = bounds.y + (bounds.height / 2.0).floor();
    let mut filter = WindowFilter {
        included_window_identifiers: [identity.handle, background.handle].into(),
        ..Default::default()
    };
    for (x, expected) in [
        (edge - 1.0, identity),
        (edge, background),
        (edge - 0.25, identity),
        (edge + 0.25, background),
    ] {
        let filtered = native::hit_test(x, y, Some(&filter))?.map(|window| window.identity);
        assert_eq!(filtered, Some(expected), "Filtered hit at ({x}, {y})");
        if owned_foreground {
            assert_eq!(
                native::window_at(x, y)?.identity,
                expected,
                "Root hit at ({x}, {y})"
            );
        }
        assert_foreground();
    }
    assert!(native::hit_test(f64::NAN, y, Some(&filter))?.is_none());
    filter.excluded_window_identifiers.insert(identity.handle);
    filter
        .included_owner_application_identifiers
        .insert("owned".into());
    let x = edge - 0.25;
    let candidates = native::windows_matching(Some((x, y)), Some(&filter), true)?;
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].identity, background);
    assert!(filter.includes(background.handle, background.process.into(), Some("owned")));
    assert!(native::hit_test(x, y, Some(&filter))?.is_none());
    drop(probe);
    assert_foreground();
    Ok(())
}

fn expect_error<T>(result: std::result::Result<T, Error>, expected: Error) {
    assert_eq!(result.err(), Some(expected));
}

fn check_geometry(identity: WindowIdentity, child: WindowIdentity, desired: Rect) -> Result<usize> {
    let wrong_process = WindowIdentity {
        process: identity.process.wrapping_add(1).max(1),
        ..identity
    };
    let wrong_thread = WindowIdentity {
        thread: identity.thread.wrapping_add(1).max(1),
        ..identity
    };
    expect_error(native::window(wrong_process), Error::TargetChanged);
    expect_error(native::window(wrong_thread), Error::TargetChanged);
    expect_error(
        native::set_frame(wrong_process, desired),
        Error::TargetChanged,
    );
    expect_error(
        native::set_state(wrong_thread, WindowState::Minimized),
        Error::TargetChanged,
    );
    for malformed in [
        WindowIdentity {
            handle: 0,
            ..identity
        },
        WindowIdentity {
            process: 0,
            ..identity
        },
        WindowIdentity {
            thread: 0,
            ..identity
        },
    ] {
        expect_error(native::window(malformed), Error::InvalidInput);
    }
    expect_error(
        native::set_frame(
            identity,
            Rect {
                x: f64::NAN,
                ..desired
            },
        ),
        Error::InvalidInput,
    );
    let unchanged = native::window(identity)?;
    assert_eq!(unchanged.frame, desired, "Rejected input changed the frame");
    assert!(!unchanged.minimized, "Rejected input minimized the window");

    let constrained = native::set_frame(
        identity,
        Rect {
            width: 1.0,
            height: 1.0,
            ..desired
        },
    )?;
    assert!(constrained.frame.width > 1.0 && constrained.frame.height > 1.0);
    native::set_frame(identity, desired)?;

    let displays = native::displays()?;
    let area = displays
        .iter()
        .find(|display| display.is_main)
        .ok_or_else(|| io::Error::other("No primary display"))?
        .visible_frame;
    // Leave an odd width after the two insets, including on even-width displays.
    let inset = if area.width % 2.0 == 0.0 { 4.5 } else { 4.0 };
    assert_eq!((area.width / 2.0 - inset).fract(), 0.5);
    let placement = |column| PlacementRequest {
        placement: Placement::Grid {
            columns: 2,
            rows: 1,
            column,
            row: 0,
            column_span: 1,
            row_span: 1,
        },
        display: DisplayTarget::Main {},
        area: DisplayArea::Visible,
        inset,
    };
    let child_before = native::window(child)?;
    expect_error(native::set_frame(child, desired), Error::InvalidInput);
    expect_error(
        native::place(child, placement(0), DisplayFallback::None),
        Error::InvalidInput,
    );
    expect_error(
        native::move_to_adjacent_display(
            child,
            MoveRequest {
                direction: CycleDirection::Next,
                preserves_relative_position: true,
            },
            DisplayFallback::None,
        ),
        Error::InvalidInput,
    );
    expect_error(
        native::set_state(child, WindowState::Minimized),
        Error::InvalidInput,
    );
    expect_error(native::request_close(child), Error::InvalidInput);
    assert_eq!(native::window(child)?.frame, child_before.frame);

    // A guard can reject after geometry and native state preparation without
    // submitting a move, state change or close to the owned process.
    let rejected = || Err(Error::TargetChanged);
    expect_error(
        native::place_guarded(identity, placement(0), DisplayFallback::None, rejected),
        Error::TargetChanged,
    );
    expect_error(
        native::move_to_adjacent_display_guarded(
            identity,
            MoveRequest {
                direction: CycleDirection::Next,
                preserves_relative_position: true,
            },
            DisplayFallback::None,
            rejected,
        ),
        Error::TargetChanged,
    );
    expect_error(
        native::set_state_guarded(identity, WindowState::Minimized, rejected),
        Error::TargetChanged,
    );
    expect_error(
        native::request_close_guarded(identity, rejected),
        Error::TargetChanged,
    );
    let unchanged = native::window(identity)?;
    assert_eq!(unchanged.frame, desired);
    assert!(!unchanged.minimized);

    let left = native::place(identity, placement(0), DisplayFallback::None)?.frame;
    let placed = native::place(identity, placement(1), DisplayFallback::None)?.frame;
    let seam = (area.x + area.width / 2.0).round();
    assert_eq!(
        [
            left.x,
            left.x + left.width,
            placed.x,
            placed.x + placed.width
        ],
        [
            (area.x + inset).round(),
            seam,
            seam,
            (area.x + area.width - inset).round(),
        ],
        "Grid placements should share the rounded boundary within the primary work area {area:?}"
    );
    let vertical_edges = [
        (area.y + inset).round(),
        (area.y + area.height - inset).round(),
    ];
    for frame in [left, placed] {
        assert_eq!([frame.y, frame.y + frame.height], vertical_edges);
    }
    let movement = MoveRequest {
        direction: CycleDirection::Next,
        preserves_relative_position: displays.len() > 1,
    };
    expect_error(
        native::move_to_adjacent_display(wrong_thread, movement, DisplayFallback::None),
        Error::TargetChanged,
    );
    assert_eq!(
        native::window(identity)?.frame,
        placed,
        "Rejected movement changed the frame"
    );
    let expected = move_frame(movement, placed, &displays, DisplayFallback::None)
        .ok_or_else(|| io::Error::other("No adjacent display resolution"))?;
    let moved = native::move_to_adjacent_display(identity, movement, DisplayFallback::None)?.frame;
    assert_near(moved, expected);
    assert!(
        displays.len() > 1 || moved == placed,
        "Single-display movement changed the frame"
    );
    let missing = PlacementRequest {
        display: DisplayTarget::DisplayIdentifier {
            display_identifier: u64::MAX,
        },
        ..placement(1)
    };
    expect_error(
        native::place(identity, missing, DisplayFallback::None),
        Error::Unavailable,
    );
    assert_eq!(
        native::window(identity)?.frame,
        moved,
        "Missing display changed the frame"
    );
    Ok(displays.len())
}

fn assert_near(a: Rect, b: Rect) {
    assert!(
        [a.x - b.x, a.y - b.y, a.width - b.width, a.height - b.height]
            .into_iter()
            .all(|difference| difference.abs() <= 1.0),
        "Frame {a:?} differs from {b:?}"
    );
}

fn check_states(identity: WindowIdentity) -> Result<()> {
    for (state, minimized, maximized) in [
        (WindowState::Minimized, true, false),
        (WindowState::Normal, false, false),
        (WindowState::Maximized, false, true),
        (WindowState::Normal, false, false),
    ] {
        native::set_state(identity, state)?;
        wait_for(&format!("wait for state {state:?}"), || {
            let window = native::window(identity)?;
            Ok((window.minimized == minimized && window.maximized == maximized).then_some(()))
        })?;
    }
    Ok(())
}

fn run_owned(executable: &Path, output: &Path) -> Result<()> {
    let path = output.join(format!("target-{}", process::id()));
    fs::create_dir(&path)?;
    let scratch = Scratch(path);
    let ready_file = scratch.0.join("ready.json");
    let mut child = OwnedChild(
        Command::new(executable)
            .arg(&ready_file)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?,
    );
    let ready: Ready = wait_for("wait for owned window", || {
        if let Some(exit) = child.0.try_wait()? {
            return Err(
                io::Error::other(format!("Owned target exited before readiness: {exit}")).into(),
            );
        }
        match fs::read(&ready_file) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    })?;
    let identity = WindowIdentity {
        handle: ready.handle,
        process: ready.process,
        thread: ready.thread,
    };
    assert_eq!(identity.process, child.0.id());
    assert_ne!(identity.thread, 0);
    assert_eq!(
        identify(handle(identity)),
        identity,
        "Ready window does not belong to the child"
    );
    let dpi = unsafe { GetThreadDpiAwarenessContext() };
    let owned_foreground = unsafe {
        SetForegroundWindow(handle(identity));
        GetForegroundWindow() == handle(identity)
    };
    if owned_foreground {
        assert_eq!(native::foreground_window_identity()?, identity);
        assert_eq!(native::foreground_window()?.identity, identity);
        assert_eq!(unsafe { GetForegroundWindow() }, handle(identity));
    } else {
        println!("Windows declined foreground activation; using owned filtered bounds.");
    }
    let original = native::window(identity)?;
    assert_eq!(original.title, TITLE);
    assert!(visible(identity)?);
    println!("Owned window {identity:?}: {:?}", original.frame);
    check_filters(identity)?;

    let desired = Rect {
        x: original.frame.x + 20.0,
        y: original.frame.y + 20.0,
        width: 480.0,
        height: 360.0,
    };
    let positioned = native::set_frame(identity, desired)?.frame;
    assert_eq!(positioned, desired);
    check_hits(identity, positioned, owned_foreground)?;

    let cloak = ready_file.with_extension("json.cloak");
    fs::write(&cloak, b"1")?;
    wait_for("wait for cloak", || Ok(cloaked(identity)?.then_some(())))?;
    assert!(!visible(identity)?);
    assert_eq!(native::window(identity)?.identity, identity);
    fs::remove_file(cloak)?;
    wait_for("wait for uncloaked enumeration", || {
        Ok((!cloaked(identity)? && visible(identity)?).then_some(()))
    })?;

    let child_identity = WindowIdentity {
        handle: ready.child,
        ..identity
    };
    assert_eq!(identify(handle(child_identity)), child_identity);
    let display_count = check_geometry(identity, child_identity, desired)?;
    check_states(identity)?;
    native::set_frame(identity, desired)?;
    assert_ne!(
        unsafe { AreDpiAwarenessContextsEqual(dpi, GetThreadDpiAwarenessContext()) },
        0,
        "SDK did not restore thread DPI awareness"
    );

    let refuse = ready_file.with_extension("json.refuse");
    let refused = ready_file.with_extension("json.refused");
    fs::write(&refuse, b"1")?;
    native::request_close(identity)?;
    wait_for("wait for close refusal", || {
        assert!(
            child.0.try_wait()?.is_none(),
            "Owned target exited during close refusal"
        );
        Ok(fs::exists(&refused)?.then_some(()))
    })?;
    assert_eq!(native::window(identity)?.identity, identity);
    fs::remove_file(refuse)?;
    native::request_close(identity)?;
    let exit = wait_for("wait for owned close", || Ok(child.0.try_wait()?))?;
    assert!(exit.success(), "Owned close returned {exit}");
    expect_error(native::window(identity), Error::TargetChanged);
    expect_error(native::set_frame(identity, desired), Error::TargetChanged);
    expect_error(native::request_close(identity), Error::TargetChanged);

    let result = json!({
        "status": "passed",
        "processArchitecture": env::consts::ARCH,
        "targetProcess": identity.process,
        "displayCount": display_count,
        "foregroundVerified": owned_foreground,
        "steps": [
            "owned Unicode identity and visible enumeration",
            "numeric and application filters",
            "physical frame, z order and fractional filtered hit testing",
            "DWM cloak and explicit identity access",
            "identity and input rejection, constrained frame, placement and movement",
            "child window effects and guarded submissions rejected without touching owned targets",
            "fractional grid placement shares rounded pixel boundaries",
            "minimize, maximize and restore with thread DPI restoration",
            "queued close refusal, normal exit and stale identity",
        ],
    });
    fs::write(
        output.join("result.json"),
        serde_json::to_vec_pretty(&result)?,
    )?;
    println!("Window Management native cross-process acceptance passed.");
    Ok(())
}

pub fn run() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let (Some(executable), Some(output), None) = (args.next(), args.next(), args.next()) else {
        return Err(io::Error::other("Provide the owned executable and evidence directory").into());
    };
    let executable = fs::canonicalize(executable)?;
    let output = PathBuf::from(output);
    fs::create_dir_all(&output)?;
    run_owned(&executable, &fs::canonicalize(output)?)
}
