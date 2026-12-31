use crate::windows::coordinates::{frame_coordinate, hit_coordinate};
use crate::{
    Display, DisplayFallback, MovePlan, MoveRequest, PlacementRequest, Rect, WindowFilter,
};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    UI::{HiDpi::*, WindowsAndMessaging::*},
};

/// Stable native identity checked before every requested operation. HWND reuse within
/// one PID/thread is still possible; validation is best effort, not an atomic guarantee.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowIdentity {
    /// The `HWND`.
    pub handle: u64,
    /// The process that owns the window.
    pub process: u32,
    /// The thread that owns the window.
    pub thread: u32,
}
/// Immutable metadata, owning its title independently of later native changes.
#[derive(Debug, Clone)]
pub struct WindowSnapshot {
    /// The window.
    pub identity: WindowIdentity,
    /// The frame in physical pixels.
    pub frame: Rect,
    /// The title.
    pub title: String,
    /// Whether the window is minimized.
    pub minimized: bool,
    /// Whether the window is maximized.
    pub maximized: bool,
}
/// Native window state. Callers choose a named state, never a Win32/ABI number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowState {
    /// Neither minimized nor maximized.
    Normal,
    /// Minimized.
    Minimized,
    /// Maximized.
    Maximized,
}
/// An explicit native failure. Native codes are diagnostic, never permission-grant claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// A frame or point is invalid.
    InvalidInput,
    /// The window or display does not exist.
    Unavailable,
    /// The window handle now belongs to another window.
    TargetChanged,
    /// A Windows error code.
    Native(u32),
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidInput => f.write_str("Invalid window, frame or point"),
            Self::Unavailable => f.write_str("The window or display is unavailable"),
            Self::TargetChanged => f.write_str("The window closed or was replaced"),
            Self::Native(code) => write!(f, "Windows returned error {code}"),
        }
    }
}
impl std::error::Error for Error {}
struct DpiContext(DPI_AWARENESS_CONTEXT);
impl DpiContext {
    fn enter() -> Result<Self, Error> {
        let old =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if old.is_null() {
            Err(native_error())
        } else {
            Ok(Self(old))
        }
    }
}
impl Drop for DpiContext {
    fn drop(&mut self) {
        unsafe {
            SetThreadDpiAwarenessContext(self.0);
        }
    }
}
fn native_error() -> Error {
    Error::Native(unsafe { GetLastError() })
}
fn identity(hwnd: HWND) -> Result<WindowIdentity, Error> {
    let mut process = 0;
    let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut process) };
    if thread == 0 || process == 0 {
        return Err(Error::Unavailable);
    }
    Ok(WindowIdentity {
        handle: hwnd as usize as u64,
        process,
        thread,
    })
}
fn input_handle(value: WindowIdentity) -> Result<HWND, Error> {
    let hwnd = value.handle as usize as HWND;
    if hwnd.is_null()
        || hwnd as usize as u64 != value.handle
        || value.process == 0
        || value.thread == 0
    {
        return Err(Error::InvalidInput);
    }
    Ok(hwnd)
}
fn verify_identity(hwnd: HWND, expected: WindowIdentity) -> Result<(), Error> {
    if identity(hwnd) != Ok(expected) {
        Err(Error::TargetChanged)
    } else {
        Ok(())
    }
}
fn checked(value: WindowIdentity) -> Result<HWND, Error> {
    let hwnd = input_handle(value)?;
    verify_effect_target(hwnd, value)?;
    Ok(hwnd)
}

fn verify_effect_target(hwnd: HWND, expected: WindowIdentity) -> Result<(), Error> {
    verify_identity(hwnd, expected)?;
    // Public frame coordinates are in virtual-desktop space. Child HWNDs
    // use parent-relative placement coordinates and are outside this API.
    if unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32 & WS_CHILD != 0
        || unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd
        || hwnd == unsafe { GetDesktopWindow() }
    {
        return Err(Error::InvalidInput);
    }
    Ok(())
}
fn window_failure(hwnd: HWND, expected: WindowIdentity) -> Error {
    let error = native_error();
    verify_identity(hwnd, expected).err().unwrap_or(error)
}
fn frame_from_rect(rect: RECT) -> Rect {
    Rect {
        x: f64::from(rect.left),
        y: f64::from(rect.top),
        width: (i64::from(rect.right) - i64::from(rect.left)) as f64,
        height: (i64::from(rect.bottom) - i64::from(rect.top)) as f64,
    }
}

fn read_frame(hwnd: HWND, identity: WindowIdentity) -> Result<Rect, Error> {
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
        return Err(window_failure(hwnd, identity));
    }
    Ok(frame_from_rect(rect))
}

fn snapshot(hwnd: HWND, expected: Option<WindowIdentity>) -> Result<WindowSnapshot, Error> {
    let identity = match expected {
        Some(expected) => {
            verify_identity(hwnd, expected)?;
            expected
        }
        None => identity(hwnd)?,
    };
    snapshot_metadata(hwnd, identity, read_frame(hwnd, identity)?)
}

fn physical_point(x: f64, y: f64) -> Option<POINT> {
    Some(POINT {
        x: hit_coordinate(x)?,
        y: hit_coordinate(y)?,
    })
}

fn point_snapshot(
    hwnd: HWND,
    identity: WindowIdentity,
    point: POINT,
) -> Result<Option<WindowSnapshot>, Error> {
    let frame = read_frame(hwnd, identity)?;
    if !frame.contains(f64::from(point.x), f64::from(point.y)) || unsafe { IsIconic(hwnd) } != 0 {
        return Ok(None);
    }
    let result = snapshot_metadata(hwnd, identity, frame)?;
    Ok((!result.minimized).then_some(result))
}

fn snapshot_metadata(
    hwnd: HWND,
    identity: WindowIdentity,
    frame: Rect,
) -> Result<WindowSnapshot, Error> {
    let length = unsafe { GetWindowTextLengthW(hwnd) }.clamp(0, 32767) as usize;
    let mut title = vec![0_u16; length + 1];
    let used =
        unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) }.max(0) as usize;
    let result = WindowSnapshot {
        identity,
        frame,
        title: String::from_utf16_lossy(&title[..used]),
        minimized: unsafe { IsIconic(hwnd) } != 0,
        maximized: unsafe { IsZoomed(hwnd) } != 0,
    };
    verify_identity(hwnd, identity)?;
    Ok(result)
}
/// Enumerate visible top-level windows in native z order, excluding tool and DWM-cloaked windows.
/// Windows invalidated during enumeration are skipped; failure to enumerate is reported.
pub fn windows() -> Result<Vec<WindowSnapshot>, Error> {
    windows_matching(None, None, false)
}

/// Enumerate non-minimized visible top-level windows whose bounds contain a physical point.
/// Results retain native z order. Bounds do not model a window's input region.
pub fn windows_at(x: f64, y: f64) -> Result<Vec<WindowSnapshot>, Error> {
    windows_matching(Some((x, y)), None, false)
}

/// Filter visible windows before sampling metadata. An optional point restricts the
/// search to non-minimized bounds. Defer application filtering for a caller resolver.
pub fn windows_matching(
    point: Option<(f64, f64)>,
    filter: Option<&WindowFilter>,
    defer_application: bool,
) -> Result<Vec<WindowSnapshot>, Error> {
    let point = match point {
        Some((x, y)) => match physical_point(x, y) {
            Some(point) => Some(point),
            None => return Ok(Vec::new()),
        },
        None => None,
    };
    let mut windows = Vec::new();
    visit_snapshots(point, filter, defer_application, |value| {
        windows.push(value);
        true
    })?;
    Ok(windows)
}

/// Capture the first visible, non-minimized window whose bounds contain a physical
/// point and whose native IDs match the filter. No application identifier is supplied.
/// Invalid points and absent matches return `None`.
pub fn hit_test(
    x: f64,
    y: f64,
    filter: Option<&WindowFilter>,
) -> Result<Option<WindowSnapshot>, Error> {
    let Some(point) = physical_point(x, y) else {
        return Ok(None);
    };
    let mut hit = None;
    visit_snapshots(Some(point), filter, false, |value| {
        hit = Some(value);
        false
    })?;
    Ok(hit)
}

fn visit_snapshots(
    point: Option<POINT>,
    filter: Option<&WindowFilter>,
    defer_application: bool,
    mut visit: impl FnMut(WindowSnapshot) -> bool,
) -> Result<(), Error> {
    visit_windows(|hwnd| {
        let Ok(identity) = identity(hwnd) else {
            return true;
        };
        if filter.is_some_and(|filter| {
            !filter.includes_native_candidate(
                identity.handle,
                i64::from(identity.process),
                defer_application,
            )
        }) {
            return true;
        }
        let value = match point {
            Some(point) => point_snapshot(hwnd, identity, point),
            None => read_frame(hwnd, identity)
                .and_then(|frame| snapshot_metadata(hwnd, identity, frame))
                .map(Some),
        };
        match value {
            Ok(Some(value)) => visit(value),
            _ => true,
        }
    })
}

fn visit_windows<V: FnMut(HWND) -> bool>(visit: V) -> Result<(), Error> {
    struct Enumeration<V> {
        visit: V,
        stopped: bool,
    }

    unsafe extern "system" fn collect<V: FnMut(HWND) -> bool>(hwnd: HWND, data: LPARAM) -> i32 {
        let mut cloaked = 0_u32;
        let cloak_known = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as u32,
                &mut cloaked as *mut _ as *mut _,
                std::mem::size_of::<u32>() as u32,
            )
        } >= 0;
        if unsafe { IsWindowVisible(hwnd) } != 0
            && unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOOLWINDOW == 0
            && !(cloak_known && cloaked != 0)
        {
            let state = unsafe { &mut *(data as *mut Enumeration<V>) };
            state.stopped = !(state.visit)(hwnd);
            return i32::from(!state.stopped);
        }
        1
    }
    let _dpi = DpiContext::enter()?;
    let mut state = Enumeration {
        visit,
        stopped: false,
    };
    // EnumWindows returns zero both after a stopped callback and on failure.
    if unsafe { EnumWindows(Some(collect::<V>), &mut state as *mut _ as LPARAM) } == 0
        && !state.stopped
    {
        return Err(native_error());
    }
    Ok(())
}
/// Query a known window only while its captured PID/thread match before and after sampling.
pub fn window(value: WindowIdentity) -> Result<WindowSnapshot, Error> {
    let _dpi = DpiContext::enter()?;
    snapshot(input_handle(value)?, Some(value))
}
/// Capture the foreground window's identity without reading window metadata or changing DPI context.
/// No foreground owner returns `Unavailable`. A change of foreground window during capture
/// returns `TargetChanged`.
pub fn foreground_window_identity() -> Result<WindowIdentity, Error> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return Err(Error::Unavailable);
    }
    let owner = identity(hwnd);
    if unsafe { GetForegroundWindow() } != hwnd {
        return Err(Error::TargetChanged);
    }
    owner
}
/// Capture the foreground window's current identity without activating anything.
pub fn foreground_window() -> Result<WindowSnapshot, Error> {
    let _dpi = DpiContext::enter()?;
    snapshot(unsafe { GetForegroundWindow() }, None)
}
/// Resolve the root native window at a physical virtual-desktop point.
/// Fractional coordinates sample the pixel containing the point, including at negative origins.
pub fn window_at(x: f64, y: f64) -> Result<WindowSnapshot, Error> {
    let _dpi = DpiContext::enter()?;
    let point = physical_point(x, y).ok_or(Error::InvalidInput)?;
    let hwnd = unsafe { WindowFromPoint(point) };
    if hwnd.is_null() {
        return Err(Error::Unavailable);
    }
    snapshot(unsafe { GetAncestor(hwnd, GA_ROOT) }, None)
}
/// Enumerate full/usable monitor areas without changing global DPI settings.
pub fn displays() -> Result<Vec<Display>, Error> {
    let _dpi = DpiContext::enter()?;
    read_displays()
}

fn read_displays() -> Result<Vec<Display>, Error> {
    let mut values = Vec::new();
    unsafe extern "system" fn collect(
        monitor: HMONITOR,
        _: HDC,
        _: *mut RECT,
        data: LPARAM,
    ) -> i32 {
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
            unsafe { &mut *(data as *mut Vec<Display>) }.push(Display {
                frame: frame_from_rect(info.rcMonitor),
                visible_frame: frame_from_rect(info.rcWork),
                identifier: Some(monitor as usize as u64),
                is_main: info.dwFlags & MONITORINFOF_PRIMARY != 0,
            });
        }
        1
    }
    if unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(collect),
            &mut values as *mut _ as LPARAM,
        )
    } == 0
    {
        return Err(native_error());
    }
    if values.is_empty() {
        return Err(Error::Unavailable);
    }
    Ok(values)
}
/// Set a finite frame while retaining activation and z order. Returns the actual
/// native frame, which can differ when an application imposes size constraints.
pub fn set_frame(value: WindowIdentity, frame: Rect) -> Result<WindowSnapshot, Error> {
    let _dpi = DpiContext::enter()?;
    write_frame(value, frame, || Ok(()))
}

fn write_frame<E: From<Error>>(
    value: WindowIdentity,
    frame: Rect,
    guard: impl FnOnce() -> Result<(), E>,
) -> Result<WindowSnapshot, E> {
    let hwnd = checked(value)?;
    if frame.width < 0.0 || frame.height < 0.0 {
        return Err(Error::InvalidInput.into());
    }
    let (x, y, w, h) = (
        frame_coordinate(frame.x).ok_or(Error::InvalidInput)?,
        frame_coordinate(frame.y).ok_or(Error::InvalidInput)?,
        frame_coordinate(frame.width).ok_or(Error::InvalidInput)?,
        frame_coordinate(frame.height).ok_or(Error::InvalidInput)?,
    );
    guard()?;
    verify_effect_target(hwnd, value)?;
    if unsafe { SetWindowPos(hwnd, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE) } == 0 {
        return Err(window_failure(hwnd, value).into());
    }
    Ok(snapshot(hwnd, Some(value))?)
}

fn capture_frame(value: WindowIdentity) -> Result<(HWND, Rect), Error> {
    let hwnd = checked(value)?;
    let frame = read_frame(hwnd, value)?;
    verify_effect_target(hwnd, value)?;
    Ok((hwnd, frame))
}

/// Place a captured window using the same request resolution as other adapters.
pub fn place(
    value: WindowIdentity,
    request: PlacementRequest,
    fallback: DisplayFallback,
) -> Result<WindowSnapshot, Error> {
    place_guarded(value, request, fallback, || Ok(()))
}

/// Resolve placement before calling the host's guard immediately before submission.
pub fn place_guarded<E: From<Error>>(
    value: WindowIdentity,
    request: PlacementRequest,
    fallback: DisplayFallback,
    guard: impl FnOnce() -> Result<(), E>,
) -> Result<WindowSnapshot, E> {
    let _dpi = DpiContext::enter()?;
    let (_, current_frame) = capture_frame(value)?;
    let displays = read_displays()?;
    let frame =
        crate::placement_frame_rounding_grid_edges(request, current_frame, &displays, fallback)
            .ok_or(Error::Unavailable)?;
    write_frame(value, frame, guard)
}

/// Move a captured window between displays without changing the global DPI context.
pub fn move_to_adjacent_display(
    value: WindowIdentity,
    request: MoveRequest,
    fallback: DisplayFallback,
) -> Result<WindowSnapshot, Error> {
    move_to_adjacent_display_guarded(value, request, fallback, || Ok(()))
}

/// Resolve movement before calling the host's guard immediately before submission.
pub fn move_to_adjacent_display_guarded<E: From<Error>>(
    value: WindowIdentity,
    request: MoveRequest,
    fallback: DisplayFallback,
    guard: impl FnOnce() -> Result<(), E>,
) -> Result<WindowSnapshot, E> {
    let _dpi = DpiContext::enter()?;
    let (hwnd, current) = capture_frame(value)?;
    let displays = read_displays()?;
    let plan = crate::move_plan(request, current, &displays, fallback).ok_or(Error::Unavailable)?;
    apply_movement(
        value,
        current,
        plan,
        |identity, frame| {
            verify_effect_target(hwnd, identity)?;
            Ok(snapshot_metadata(hwnd, identity, frame)?)
        },
        write_frame,
        guard,
    )
}

fn apply_movement<E, G: FnOnce() -> Result<(), E>>(
    identity: WindowIdentity,
    current: Rect,
    plan: MovePlan,
    retain_snapshot: impl FnOnce(WindowIdentity, Rect) -> Result<WindowSnapshot, E>,
    write_frame: impl FnOnce(WindowIdentity, Rect, G) -> Result<WindowSnapshot, E>,
    guard: G,
) -> Result<WindowSnapshot, E> {
    match plan.frame_to_write(current) {
        Some(frame) => write_frame(identity, frame, guard),
        None => {
            guard()?;
            retain_snapshot(identity, current)
        }
    }
}

/// Minimizes, maximizes or restores a window and returns its state right after the request.
/// The application may still be updating the window, so query it again to see the final state.
pub fn set_state(value: WindowIdentity, state: WindowState) -> Result<WindowSnapshot, Error> {
    set_state_guarded(value, state, || Ok(()))
}

/// Read native placement before checking the host's guard and submitting a state request.
pub fn set_state_guarded<E: From<Error>>(
    value: WindowIdentity,
    state: WindowState,
    guard: impl FnOnce() -> Result<(), E>,
) -> Result<WindowSnapshot, E> {
    let _dpi = DpiContext::enter()?;
    let hwnd = checked(value)?;
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    if unsafe { GetWindowPlacement(hwnd, &mut placement) } == 0 {
        return Err(window_failure(hwnd, value).into());
    }
    placement.showCmd = match state {
        WindowState::Normal => SW_SHOWNOACTIVATE as u32,
        WindowState::Minimized => SW_SHOWMINNOACTIVE as u32,
        WindowState::Maximized => SW_SHOWMAXIMIZED as u32,
    };
    guard()?;
    verify_effect_target(hwnd, value)?;
    if unsafe { SetWindowPlacement(hwnd, &placement) } == 0 {
        return Err(window_failure(hwnd, value).into());
    }
    Ok(snapshot(hwnd, Some(value))?)
}

/// Post an ordinary close request after checking native identity. Success means
/// accepted by the native queue, not that the application closed or saved data.
pub fn request_close(value: WindowIdentity) -> Result<(), Error> {
    request_close_guarded(value, || Ok(()))
}

/// Check the host's guard before posting a close request to the recorded window.
pub fn request_close_guarded<E: From<Error>>(
    value: WindowIdentity,
    guard: impl FnOnce() -> Result<(), E>,
) -> Result<(), E> {
    let hwnd = checked(value)?;
    guard()?;
    verify_effect_target(hwnd, value)?;
    if unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } == 0 {
        Err(window_failure(hwnd, value).into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
