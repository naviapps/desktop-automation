# Window Management

Find, place and move windows on macOS and Windows.

- **Layouts as values.** Describe a grid cell, a centered window or a move to the next display once.
  The same request can be saved, tested without a desktop and used on both platforms.
- **Any number of displays.** Windows go to the display they overlap most. Coordinates can be
  negative and displays can have different sizes.
- **No surprises for the user.** The crate never asks for a permission. If the window that you
  captured is gone, you get an error instead of a change to another window.

## Usage

```sh
cargo add window-management --features native
```

Without the `native` feature, the crate has only the layout and filter functions. They work on any
platform.

Compute a frame from the displays and the current window:

```rust
use window_management::{
    Display, DisplayArea, DisplayFallback, DisplayTarget, Placement, PlacementRequest, Rect,
    placement_frame,
};

let frame = Rect { x: 0.0, y: 0.0, width: 1200.0, height: 800.0 };
let display = Display {
    frame,
    visible_frame: Rect { height: 760.0, ..frame },
    identifier: Some(1),
    is_main: true,
};
let window = Rect { x: 120.0, y: 80.0, width: 400.0, height: 300.0 };
let right_half = PlacementRequest {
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

let target = placement_frame(right_half, window, &[display], DisplayFallback::None).unwrap();
assert_eq!(target, Rect { x: 600.0, y: 0.0, width: 600.0, height: 760.0 });
```

`move_frame` does the same for a move to the next or previous display. All frames of one call must
use the same coordinate space. The origin is at the top left of the primary display.

## macOS

Needs macOS 11 or later.

```rust,ignore
use window_management::macos::{
    MainThreadMarker, PlacementError, Query, Selection, place_focused_window,
};
use window_management::{DisplayFallback, PlacementRequest, WindowFilter};

fn place(request: PlacementRequest) -> Result<(), PlacementError> {
    let main = MainThreadMarker::new().expect("call this on the main thread");
    place_focused_window(main, request, DisplayFallback::FirstDisplay)
}

fn print_windows() {
    let filter = WindowFilter::default();
    for window in Query::new(Selection::All, &filter).read().unwrap_or_default() {
        println!("{:?}: {:?}", window.owner_name, window.frame);
    }
}
```

| To                                    | Use                                                      |
| ------------------------------------- | -------------------------------------------------------- |
| List windows from front to back       | `Query`                                                  |
| Place or move the focused window      | `place_focused_window`, `move_focused_window`            |
| Close, minimize or toggle full screen | `control_focused_window`                                 |
| Control the window under the pointer  | `capture_window` or `WindowCapture`, then `place_window` |

Control needs the Accessibility permission. Titles in the window list need the Screen Recording
permission. A command succeeds when the window accepts it. The application can still ask to save
before it closes. Coordinates are in points.

`capture_window` waits for the application that owns the window. `WindowCapture` does so on its own
thread and gives up at a deadline, which suits an event tap.

## Windows

Needs Windows 10 version 1703 or later.

```rust,ignore
use window_management::windows::{Error, WindowSnapshot, foreground_window_identity, place};
use window_management::{DisplayFallback, PlacementRequest};

fn place_foreground(request: PlacementRequest) -> Result<WindowSnapshot, Error> {
    let window = foreground_window_identity()?;
    place(window, request, DisplayFallback::FirstDisplay)
}
```

| To                                   | Use                                                                         |
| ------------------------------------ | --------------------------------------------------------------------------- |
| List windows from front to back      | `windows`, `windows_at`, or `windows_matching` with a filter                |
| Find the window under a point        | `hit_test` for visible windows, `window_at` for the one that receives input |
| Read displays                        | `displays`                                                                  |
| Place, move or resize                | `place`, `move_to_adjacent_display`, `set_frame`                            |
| Minimize, maximize, restore or close | `set_state`, `request_close`                                                |

Commands take the `WindowIdentity` of the window and return its actual frame, which the application
can limit. Coordinates are in physical pixels, whatever the DPI awareness of the process.
Neighboring grid cells share an edge without gaps. Each function with the `_guarded` suffix calls
your closure just before the change, so you can stop it.

## Saved requests

`PlacementRequest`, `MoveRequest` and `WindowFilter` implement Serde. Unknown fields, duplicate fields
and nulls are errors. Enable `float_roundtrip` in `serde_json` to keep the exact coordinates of a
`DisplayTarget::Point`.

## License

[MIT](https://github.com/naviapps/desktop-automation/blob/main/LICENSE)
