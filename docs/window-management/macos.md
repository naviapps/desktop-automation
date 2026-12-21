# Window Management on macOS

Use `window-management-macos` to read Core Graphics window snapshots and
control windows through Accessibility. The Rust adapter links Apple frameworks
directly. See [installation](README.md#installation).

## Read window snapshots

Each live query reads a fresh Core Graphics list in front-to-back order. Use
`Selection::All` for all matches, `Selection::First` for the first match,
`Selection::AtPoint` for the first match covering a Core Graphics point and
`Selection::Window(id)` for a known Core Graphics window ID. The default list
covers on-screen windows apart from desktop elements, and the known-ID query
uses Core Graphics' include-window option. This example finds a window at a
point for one application.

```rust
use window_management::SnapshotFilter;
use window_management_macos::{Query, Selection, WindowSnapshot};

fn window_for_application_at(
    x: f64,
    y: f64,
    bundle_identifier: &str,
) -> Option<Vec<WindowSnapshot>> {
    let filter = SnapshotFilter {
        included_owner_application_identifiers: [bundle_identifier.to_owned()].into(),
        ..SnapshotFilter::default()
    };
    Query::new(Selection::AtPoint { x, y }, &filter).read()
}
```

`None` indicates an unavailable window list. An empty vector indicates no
matches, and `AtPoint` returns at most one snapshot. Each snapshot owns its
metadata, with optional title, owner name and bundle identifier. Use
`Query::read_first_owner_bundle_identifier` when you need only the first
matching owner's bundle identifier. That method also returns `None` if there is
no match or the first match has no bundle identifier.

Queries default to normal-level windows. Set `Query::levels` to the exact
eligible Core Graphics levels to include windows such as floating palettes.
Point queries use window bounds and skip windows with reported alpha zero.
Partly transparent windows, windows without reported alpha and overlays that
ignore mouse events can still win a bounds hit. Non-point queries keep eligible
windows at any alpha.

Layer, frame, point and numeric-ID checks precede owner metadata lookup.
`Query::read` resolves bundle identifiers by default, and `bundle_identifier(pid)`
is available separately. Use `read_default_with` to supply a host resolver and
convert the query point for `AtPoint`. Use `read_with` to also supply Core
Graphics options and a relative window ID. If your host already has a Core
Graphics list, see the safety contract for `Query::project` in the
[macOS query API](../../crates/window-management-macos/src/lib.rs).

## Control the focused window

Call control functions with a `MainThreadMarker` from the application's main
thread. The SDK checks Accessibility trust without prompting. Your application
handles permission prompts and can inspect `AccessibilityError` when a request
fails.

```rust
use window_management::{DisplayArea, DisplayTarget, Placement, PlacementRequest};
use window_management_macos::{
    DisplayFallback, MainThreadMarker, WindowPlacementError, place_focused_window,
};

fn fill_main_display(main: MainThreadMarker) -> Result<(), WindowPlacementError> {
    let request = PlacementRequest {
        placement: Placement::Fill {},
        display: DisplayTarget::Main {},
        area: DisplayArea::Visible,
        inset: 0.0,
    };
    place_focused_window(main, request, DisplayFallback::None)
}
```

Get the marker with `MainThreadMarker::new()` in a main-thread handler. Use
`move_focused_window(main, request, fallback)` with a `MoveRequest` to cycle
displays. Movement and containing-display placement use the same captured
window for reading and writing. Explicit display targets can be resolved
without reading its frame. Display point targets use the primary display's
top-left origin. Choose `DisplayFallback::FirstDisplay` to try the first
display in [display order](README.md#plan-a-window-frame) when the target is
missing, or `DisplayFallback::None` to receive a display error. Placement and
movement errors distinguish a missing display, a read failure and a write
failure. See the [placement API](../../crates/window-management-macos/src/placement.rs).

Use `perform_focused_window_command(main, command)` with
`FocusedWindowCommand::Close`, `Minimize` or `ToggleFullScreen`. The command
resolves the focused window once and uses its native Accessibility control.
Successful close and full-screen requests can finish later. The application
controls whether it prompts to save. See the
[command API](../../crates/window-management-macos/src/accessibility.rs).

## Capture and place a window at a point

Use Accessibility hit testing to retain the window for later placement. Pass a
point in Accessibility coordinates with the origin at the primary display's
top-left. The hit must be a window or resolve to a top-level window in the same
process. The resulting window's frame must contain the point. Sheets and
drawers are ineligible.

Keep a `BoundedWindowCapture` for time-sensitive input callbacks. Construct it
in advance to warm the Accessibility client. Each call takes an absolute
deadline. It returns by that deadline apart from ordinary thread scheduling,
even if the native call is still running. While the native call finishes, the
worker rejects other requests and discards the expired result. The owner
callback runs on the worker, before inspecting the hit's role or frame. Return
the owner value needed for subsequent identity checks, or `None` to reject it.

```rust
use std::time::{Duration, Instant};
use window_management::{PlacementRequest, Rect};
use window_management_macos::{
    BoundedWindowCapture, CapturedWindow, DisplayFallback, MainThreadMarker, place_window,
    read_window_frame,
};

fn capture_at_point<Owner: Send + 'static>(
    capture: &BoundedWindowCapture,
    point: (f64, f64),
    own_pid: i32,
    admit_owner: impl FnOnce(i32) -> Option<Owner> + Send + 'static,
) -> Option<(CapturedWindow, Owner)> {
    capture.capture(
        point,
        own_pid,
        0.05,
        Instant::now() + Duration::from_millis(150),
        admit_owner,
    )
}

fn place_captured(
    main: MainThreadMarker,
    window: &CapturedWindow,
    request: PlacementRequest,
) -> Result<Rect, Box<dyn std::error::Error>> {
    place_window(main, window, request, DisplayFallback::None)?;
    Ok(read_window_frame(window)?)
}
```

Both capture paths silently check Accessibility trust. Pass zero for the
excluded PID to include all processes. The messaging timeout in seconds applies
to the hit element and any distinct top-level window after the system-wide
lookup. For synchronous lookup on your own thread, use
`capture_accessibility_window`. Its continuation runs between native calls and
can cancel the capture at those points. `prepare_accessibility_capture` can
initialize the client on the calling thread in advance.

`CapturedWindow` retains the exact Accessibility reference and can move to
another thread with exclusive ownership. Before a deferred placement, recheck
the captured application's identity in your host. Call `place_window` on the
main thread with the retained window. It uses a 0.2-second messaging timeout,
reads the current frame and checks that every changed attribute is writable
before writing. Position is written first, and it may remain changed if the
subsequent size write fails. `read_window_frame` uses the captured element's
current timeout on the caller's thread and returns a finite, positive-sized
frame. See the [capture API](../../crates/window-management-macos/src/capture.rs).
