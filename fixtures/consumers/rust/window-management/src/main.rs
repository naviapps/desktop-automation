use window_management::{
    Display, DisplayArea, DisplayQuery, DisplayTarget, Placement, PlacementRequest, Rect,
    SnapshotFilter, index_containing_point, placement_frame, select_display,
};

// Keep the selected adapter dependency in foreign-platform compile checks.
#[cfg(all(feature = "macos", not(target_os = "macos")))]
use window_management_macos as _;
#[cfg(all(feature = "windows", not(windows)))]
use window_management_windows as _;

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn main() {
    let filter = SnapshotFilter {
        included_owner_process_identifiers: [12, i64::MIN].into(),
        included_window_identifiers: [42, u64::MAX].into(),
        ..SnapshotFilter::default()
    };
    assert!(filter.includes(u64::MAX, i64::MIN, None));
    assert!(filter.includes(42, 12, None));
    let smallest = f64::from_bits(1);
    assert_eq!(
        Placement::Fill {}.frame(rect(0.0, 0.0, 3.0 * smallest, 7.0 * smallest), 1.0),
        rect(2.0 * smallest, 2.0 * smallest, 0.0, 4.0 * smallest)
    );
    let displays = [
        Display {
            frame: rect(1000.0, 0.0, 600.0, 500.0),
            visible_frame: rect(1000.0, 20.0, 600.0, 480.0),
            identifier: Some(2),
            is_main: false,
        },
        Display {
            frame: rect(0.0, 0.0, 800.0, 600.0),
            visible_frame: rect(0.0, 40.0, 800.0, 560.0),
            identifier: Some(1),
            is_main: true,
        },
    ];
    // The center is in the gap, but the right display has greater overlap.
    let window = rect(600.0, 80.0, 640.0, 200.0);
    assert_eq!(
        select_display(&displays, DisplayQuery::ContainingWindow(window), false),
        Some(0)
    );
    assert_eq!(index_containing_point(&displays, 1000.0, 80.0), Some(1));
    let mirrored = Display {
        frame: rect(-0.0, -0.0, 800.0, 600.0),
        identifier: Some(9),
        ..displays[1]
    };
    assert_eq!(
        select_display(
            &[displays[1], mirrored],
            DisplayQuery::Point(10.0, 10.0),
            false
        ),
        Some(0)
    );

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
        inset: 10.0,
    };
    assert_eq!(
        placement_frame(request, window, &displays, false),
        Some(rect(1300.0, 30.0, 290.0, 460.0))
    );

    let removed = PlacementRequest {
        display: DisplayTarget::DisplayIdentifier {
            display_identifier: 99,
        },
        ..request
    };
    assert_eq!(placement_frame(removed, window, &displays, false), None);
    assert_eq!(
        placement_frame(removed, window, &displays, true),
        Some(rect(400.0, 50.0, 390.0, 540.0))
    );
    #[cfg(all(feature = "macos", target_os = "macos"))]
    check_macos_window_management();
    #[cfg(all(feature = "windows", windows))]
    check_windows_window_management();
    println!(
        "Standalone Rust Git WindowManagement consumer passed placement and display selection."
    );
}

#[cfg(all(feature = "macos", target_os = "macos"))]
fn check_macos_window_management() {
    use std::time::Instant;

    use window_management::MoveRequest;
    use window_management_macos::{
        AccessibilityError, BoundedWindowCapture, CapturedWindow, DisplayFallback,
        MainThreadMarker, Query, Selection, WindowPlacementError, capture_accessibility_window,
        move_focused_window, place_focused_window, place_window, prepare_accessibility_capture,
        read_window_frame,
    };

    let main = MainThreadMarker::new().expect("the fixture runs on the main thread");
    // Native macOS display identifiers are 32 bits. This request can only read display
    // metadata and must fail before resolving or changing a real window.
    let display = DisplayTarget::DisplayIdentifier {
        display_identifier: u64::MAX,
    };
    let request = PlacementRequest {
        placement: Placement::Fill {},
        display,
        area: DisplayArea::Visible,
        inset: 0.0,
    };
    assert_eq!(
        place_focused_window(main, request, DisplayFallback::None),
        Err(WindowPlacementError::DisplayNotFound(display)),
    );
    std::hint::black_box(
        move_focused_window
            as fn(
                MainThreadMarker,
                MoveRequest,
                DisplayFallback,
            ) -> Result<(), WindowPlacementError>,
    );
    fn require_send<T: Send>() {}
    require_send::<CapturedWindow>();
    std::hint::black_box(prepare_accessibility_capture as fn());
    let invalid = capture_accessibility_window((f64::NAN, 0.0), 0, 0.016, || true, |_| true);
    assert!(invalid.is_none());
    let capture = BoundedWindowCapture::new();
    assert!(
        capture
            .capture((0.0, 0.0), 0, 0.016, Instant::now(), Some)
            .is_none()
    );
    std::hint::black_box(
        place_window
            as fn(
                MainThreadMarker,
                &CapturedWindow,
                PlacementRequest,
                DisplayFallback,
            ) -> Result<(), WindowPlacementError>,
    );
    std::hint::black_box(
        read_window_frame as fn(&CapturedWindow) -> Result<Rect, AccessibilityError>,
    );

    let pid = i32::try_from(std::process::id()).unwrap();
    let filter = SnapshotFilter {
        included_owner_process_identifiers: [pid.into()].into(),
        ..SnapshotFilter::default()
    };
    let query = Query::new(Selection::All, &filter);
    match query.read() {
        Some(windows) => {
            assert!(
                windows
                    .iter()
                    .all(|window| window.owner_process_identifier == pid)
            );
            assert_eq!(
                query.read_first_owner_bundle_identifier(),
                windows
                    .into_iter()
                    .next()
                    .and_then(|window| window.owner_bundle_identifier)
            );
            println!("Native Rust window search accepted only the consumer process.");
        }
        None => println!("Native Rust window search is unavailable without a window server."),
    }
}

#[cfg(all(feature = "windows", windows))]
fn check_windows_window_management() {
    use window_management_windows::{Error, WindowIdentity, hit_test, request_close};

    assert!(hit_test(f64::NAN, 0.0, None).unwrap().is_none());
    assert_eq!(
        request_close(WindowIdentity {
            handle: 0,
            process: 0,
            thread: 0,
        }),
        Err(Error::InvalidInput)
    );
    println!("Native Rust window search and control rejected invalid input.");
}
