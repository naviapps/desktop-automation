# Window Management

Use `window-management` to calculate window frames and filter snapshots. The
native adapters discover and control live windows. Your application chooses the
target window, manages any permission onboarding and decides when to issue
commands.

## Installation

Create a [standalone Cargo project](../../README.md#installation) and choose a
published revision. Add the shared crate under `[dependencies]` in `Cargo.toml`
for frame calculations and snapshot filtering.

```toml
window-management = { git = "https://github.com/naviapps/desktop-automation.git", rev = "<FULL_PUBLISHED_COMMIT_SHA>" }
```

Save the [frame-planning example](#plan-a-window-frame) as `src/main.rs` and run
`cargo run`. To work with live windows, add the adapter for your target platform
at the same revision.

```toml
[target.'cfg(target_os = "macos")'.dependencies]
window-management-macos = { git = "https://github.com/naviapps/desktop-automation.git", rev = "<FULL_PUBLISHED_COMMIT_SHA>" }

[target.'cfg(windows)'.dependencies]
window-management-windows = { git = "https://github.com/naviapps/desktop-automation.git", rev = "<FULL_PUBLISHED_COMMIT_SHA>" }
```

For live integrations, use the helpers in the [macOS guide](macos.md) or
[Windows examples](#windows). To check a helper on its own, save it as
`src/lib.rs` and run `cargo check --lib` for its target platform.

## Plan a window frame

Supply a window frame and display geometry in one coordinate space. A
`Display` carries its full bounds, usable bounds, an optional native identifier
and a primary-display flag. Native identifiers can change with the display
configuration and should be refreshed before selecting a display. The example computes a right-half placement on the
current display and a move to the next display.

```rust
use window_management::{
    CycleDirection, Display, DisplayArea, DisplayTarget, MoveRequest, Placement, PlacementRequest,
    Rect, movement_frame, placement_frame,
};

fn main() {
    let left = Rect { x: 0.0, y: 0.0, width: 1200.0, height: 800.0 };
    let primary = Display {
        frame: left,
        visible_frame: Rect { height: 760.0, ..left },
        identifier: Some(1),
        is_main: true,
    };
    let displays = [
        primary,
        Display {
            frame: Rect { x: 1200.0, ..left },
            visible_frame: Rect { x: 1200.0, ..primary.visible_frame },
            identifier: Some(2),
            is_main: false,
        },
    ];
    let window = Rect { x: 120.0, y: 80.0, width: 400.0, height: 300.0 };
    let request = PlacementRequest {
        placement: Placement::Grid {
            columns: 2,
            rows: 1,
            column: 1,
            row: 0,
            column_span: 1,
            row_span: 1,
        },
        display: DisplayTarget::ContainingWindow {},
        area: DisplayArea::Visible,
        inset: 0.0,
    };

    let frame = placement_frame(request, window, &displays, false).unwrap();
    assert_eq!(frame.x, 600.0);
    assert_eq!(frame.width, 600.0);

    let request = MoveRequest {
        direction: CycleDirection::Next,
        preserves_relative_position: true,
    };
    let frame = movement_frame(request, window, &displays, false).unwrap();
    assert_eq!(frame.x, 1320.0);
}
```

- Use `Placement::Fill` for the whole area, `Grid` for a zero-based cell range
  or `Centered` for width and height ratios. The inset applies to the selected
  area before placement. Display targets include the primary display, a point,
  a native identifier and a zero-based ordered index.
- Display selection uses normalized full bounds in desktop points or pixels.
  The containing-display rule takes the greatest positive representable overlap,
  breaking ties by center containment and then display order. A zero-sized
  window uses center containment alone. Geometry uses ordinary finite floating-point
  coordinates and half-open edges.
- `ordered_indices` sorts by x, y, width, height and native identifier. Zero is
  a valid identifier. Missing identifiers sort last, and equal keys retain input
  order. `select_display` returns an index in the supplied slice, while
  `index_containing_point` returns the rank in display order.
- `movement_frame` cycles to the next or previous display, wrapping in display
  order. It fits the window into the visible area and preserves the window's
  relative position when requested. Set `preserves_relative_position` to
  `false` to center it. A window already on the only display keeps its
  normalized frame. `movement_plan` also exposes the frame-write decision for
  native integrations.
- Passing `true` for fallback tries the first display in display order when
  selection fails. Passing `false` reports a missing target. An empty display
  list yields no frame.

See the public [geometry and display API](../../crates/window-management/src/lib.rs)
and the [request definitions](../../crates/window-management/src/requests.rs).

## Filter snapshots

`SnapshotFilter` has include and exclude sets for window IDs, owner process IDs
and application identifiers. Every nonempty include set must match, and any
exclusion wins. Application identifiers are opaque UTF-8 strings matched byte
for byte. An unknown application identifier fails an application include set.
To defer metadata lookup, use `match_identity` with the numeric IDs and resolve
the application identifier for `RequiresApplicationIdentifier` candidates.
Apply all conditions with `includes`, or finish the application check with
`matches_application_identifier` after the numeric match. See the
[filter API](../../crates/window-management/src/snapshots.rs).

When decoding JSON, placement defaults to the containing display, visible area
and zero inset. Movement defaults to preserving relative position. Use `screen`
for the display key of a placement request. Request codecs reject duplicate
keys, unknown fields, positional arrays and explicit nulls. To preserve finite point coordinates
bit for bit, including signed zero, enable `float_roundtrip` in `serde_json`.
Use `PlacementRequest::normalized` before serializing values from untrusted
input.

When migrating saved filters, rename `includedOwnerBundleIdentifiers` and
`excludedOwnerBundleIdentifiers` to `includedOwnerApplicationIdentifiers` and
`excludedOwnerApplicationIdentifiers` before decoding. Keep the identifier
arrays intact.

## Windows

### Find windows and displays

`windows()` returns visible top-level windows in native z order, excluding tool
windows and windows that DWM reports as cloaked, including windows hidden on
other virtual desktops.
`windows_at` lists all eligible non-minimized windows whose bounds contain the
point. `hit_test` takes an optional numeric filter and returns the first eligible
match, with `Ok(None)` for an invalid point or absent match. Use `window_at` for
the root of the Win32 input hit. It returns `InvalidInput` for an invalid point
or `Unavailable` when Win32 reports no hit. Discovery leaves window activation
unchanged.

Use `foreground_window()` to read the current foreground snapshot, or
`foreground_window_identity()` to capture only its HWND, process ID and thread
ID. The identity-only call leaves the caller's DPI context unchanged and may
return `Unavailable` if there's no foreground owner or `TargetChanged` if focus
changes during capture. Pass a captured identity to `window(identity)` to refresh
that window, including a window excluded from enumeration. Call `displays()`
for full and usable monitor bounds.

Use physical virtual-desktop pixels for frames and points. Point queries floor
each coordinate, including at negative display origins. Bounds include the top
and left edges and exclude the bottom and right edges.

### Filter windows by application

For application conditions, use `windows_matching` with deferred application
matching enabled. `hit_test` evaluates application conditions with an unknown
identifier. Enumeration tests numeric conditions before reading frames, titles
or state. After traversal, resolve the application identifier in your host and
apply the full filter. This example returns the first match at a point.

```rust
use window_management::SnapshotFilter;
use window_management_windows::{Error, WindowSnapshot, windows_matching};

fn window_for_application_at(
    point: (f64, f64),
    application: &str,
    resolve_application: impl Fn(u32) -> Option<String>,
) -> Result<Option<WindowSnapshot>, Error> {
    let filter = SnapshotFilter {
        included_owner_application_identifiers: [application.to_owned()].into(),
        ..SnapshotFilter::default()
    };
    let candidates = windows_matching(Some(point), Some(&filter), true)?;
    Ok(candidates.into_iter().find(|window| {
        let identity = window.identity;
        let owner = resolve_application(identity.process);
        filter.includes(identity.handle, i64::from(identity.process), owner.as_deref())
    }))
}
```

### Move, size and control a window

Capture an identity once for the operation. For example, use the foreground
identity when handling a shortcut to place the frontmost window on its current
display.

```rust
use window_management::{DisplayArea, DisplayTarget, Placement, PlacementRequest};
use window_management_windows::{Error, WindowSnapshot, foreground_window_identity, place};

fn fill_foreground_window() -> Result<WindowSnapshot, Error> {
    let identity = foreground_window_identity()?;
    let request = PlacementRequest {
        placement: Placement::Fill {},
        display: DisplayTarget::ContainingWindow {},
        area: DisplayArea::Visible,
        inset: 0.0,
    };
    place(identity, request, false)
}
```

- Use `move_to_adjacent_display(identity, request, fallback)` with a
  `MoveRequest`, or `set_frame(identity, frame)` with an explicit rectangle.
  Frame commands round coordinates to the nearest pixel and return a fresh
  snapshot with the actual, possibly constrained frame. The native geometry
  calls restore the caller's thread DPI context.
- For grid placements, `place` rounds each boundary to the nearest pixel and
  sizes the window between those boundaries. Adjacent cells share the same
  boundary even when the grid divides a display into fractional pixel widths.
- Use `set_state(identity, WindowState::Normal)` to restore, or
  `WindowState::Minimized` or `WindowState::Maximized` to change state.
  Maximizing can activate the window. The returned snapshot reflects immediate
  readback. Query the same identity again if you need the resulting state
  after the application's UI work completes.
- Use `request_close(identity)` to post an ordinary close request. Success
  acknowledges that Windows queued the message. The application can prompt to
  save, refuse or complete the request later.

The adapter checks the captured HWND, process ID and thread ID around snapshot
sampling and before control. Control requires a top-level window. Malformed
identities, child windows and the desktop window yield `InvalidInput`. A window
that disappears or changes owners yields `TargetChanged`. Handle reuse makes
this check best effort. Synchronous frame changes can wait for the target
window's message processing. See the
[Windows adapter API](../../crates/window-management-windows/src/desktop.rs).

## License

See the [workspace license and notices](../../README.md#license).
