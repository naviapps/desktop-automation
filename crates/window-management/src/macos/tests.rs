use crate::macos::{Query, Selection, WindowSnapshot};
use crate::{Rect, WindowFilter};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFMutableDictionary, CFNumber, CFRetained, CFString, CFType,
};
use objc2_core_graphics::{
    CGWindowListOption, kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer, kCGWindowName,
    kCGWindowNumber, kCGWindowOwnerName, kCGWindowOwnerPID,
};
use std::cell::RefCell;

type Window = CFMutableDictionary<CFString, CFType>;

const FRAME: Rect = Rect {
    x: 10.0,
    y: 20.0,
    width: 70.0,
    height: 40.0,
};

fn window(id: i64, pid: i32, layer: i32, frame: Rect) -> CFRetained<Window> {
    // Match the Core Graphics bounds dictionary representation.
    let keys = ["X", "Y", "Width", "Height"].map(CFString::from_static_str);
    let values = [frame.x, frame.y, frame.width, frame.height].map(CFNumber::new_f64);
    let bounds = CFDictionary::from_slices(
        &keys.each_ref().map(|key| &**key),
        &values.each_ref().map(|value| &**value),
    );
    let window = Window::with_capacity(4);
    unsafe {
        window.set(kCGWindowBounds, &bounds);
        window.set(kCGWindowLayer, &CFNumber::new_i32(layer));
        window.set(kCGWindowNumber, &CFNumber::new_i64(id));
        window.set(kCGWindowOwnerPID, &CFNumber::new_i32(pid));
    }
    window
}

fn project(
    query: Query<'_>,
    windows: &[CFRetained<Window>],
    owner: impl Fn(i32) -> Option<String>,
    transform: impl FnOnce(f64, f64) -> (f64, f64),
) -> Vec<WindowSnapshot> {
    let source = window_list(windows);
    // The array keeps its dictionary entries alive. Callbacks only update test state.
    unsafe { query.project(source.as_opaque(), owner, transform) }
}

fn window_list(windows: &[CFRetained<Window>]) -> CFRetained<CFArray<CFType>> {
    let rows: Vec<&CFType> = windows.iter().map(|window| (**window).as_ref()).collect();
    CFArray::from_objects(&rows)
}

#[test]
fn malformed_quartz_values_are_rejected_before_owner_resolution() {
    let (number, owner_pid, layer) =
        unsafe { (kCGWindowNumber, kCGWindowOwnerPID, kCGWindowLayer) };
    let invalid: &[(&CFString, &CFType)] = &[
        (number, &CFNumber::new_i64(-1)),
        (number, &CFNumber::new_i64(i64::from(u32::MAX) + 1)),
        (number, &CFNumber::new_f64(1.5)),
        (number, &CFNumber::new_f64(f64::NAN)),
        (number, CFBoolean::new(true)),
        (owner_pid, &CFNumber::new_i32(-1)),
        (owner_pid, &CFNumber::new_i64(i64::from(i32::MAX) + 1)),
        (owner_pid, &CFNumber::new_f64(f64::INFINITY)),
        (layer, &CFNumber::new_f64(0.5)),
        (layer, CFBoolean::new(false)),
    ];
    let mut rows: Vec<_> = invalid
        .iter()
        .map(|&(key, value)| {
            let row = window(1, 1, 0, FRAME);
            row.set(key, value);
            row
        })
        .collect();
    for key in [number, owner_pid] {
        let row = window(1, 1, 0, FRAME);
        row.remove(key);
        rows.push(row);
    }
    rows.push(window(
        1,
        1,
        0,
        Rect {
            x: f64::INFINITY,
            ..FRAME
        },
    ));
    rows.push(window(i64::from(u32::MAX), i32::MAX, 0, FRAME));

    let filter = WindowFilter::default();
    let owners = RefCell::new(Vec::new());
    let snapshots = project(
        Query::new(Selection::All, &filter),
        &rows,
        |pid| {
            owners.borrow_mut().push(pid);
            None
        },
        |_, _| panic!("an unpositioned query must not transform a point"),
    );
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].window_identifier, u32::MAX);
    assert_eq!(*owners.borrow(), [i32::MAX]);
}

#[test]
fn hit_test_resolves_only_admitted_rows_until_the_first_match() {
    let outside = window(
        2,
        2,
        0,
        Rect {
            x: 0.0,
            width: 10.0,
            ..FRAME
        },
    );
    let transparent = window(3, 3, 0, FRAME);
    let winner = window(
        6,
        6,
        1,
        Rect {
            x: 80.0,
            y: 60.0,
            width: -70.0,
            height: -40.0,
        },
    );
    unsafe {
        transparent.set(kCGWindowAlpha, &CFNumber::new_f64(0.0));
        winner.set(kCGWindowAlpha, CFBoolean::new(false));
    }
    let rows = [
        window(1, 1, 2, FRAME),
        outside,
        transparent,
        window(4, 4, 0, FRAME),
        window(5, 5, 0, FRAME),
        winner,
        window(7, 7, 0, FRAME),
    ];
    let bundle = "com.example.allowed";
    let filter = WindowFilter {
        excluded_window_identifiers: [4].into(),
        included_owner_application_identifiers: [bundle.to_owned()].into(),
        ..WindowFilter::default()
    };
    let owners = RefCell::new(Vec::new());
    let mut query = Query::new(
        Selection::AtPoint {
            x: 1010.0,
            y: 1020.0,
        },
        &filter,
    );
    query.levels = &[0, 1];
    let snapshots = project(
        query,
        &rows,
        |pid| {
            owners.borrow_mut().push(pid);
            (pid == 6).then(|| bundle.to_owned())
        },
        |x, y| (x - 1000.0, y - 1000.0),
    );
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].window_identifier, 6);
    assert_eq!(snapshots[0].frame, FRAME);
    assert_eq!(*owners.borrow(), [5, 6]);

    query.selection = Selection::AtPoint { x: 10.0, y: 20.0 };
    owners.borrow_mut().clear();
    let source = window_list(&rows);
    let identifier = unsafe {
        query.project_first_owner_bundle_identifier(source.as_opaque(), |pid| {
            owners.borrow_mut().push(pid);
            (pid == 6).then(|| bundle.to_owned())
        })
    };
    assert_eq!(identifier, snapshots[0].owner_bundle_identifier);
    assert_eq!(*owners.borrow(), [5, 6]);
}

#[test]
fn first_owner_projection_stops_at_the_first_matching_row() {
    let rows = [
        window(75, 17, 0, FRAME),
        window(54, 31, 0, FRAME),
        window(42, 53, 0, FRAME),
        window(11, 97, 0, FRAME),
    ];
    unsafe { rows[0].set(kCGWindowAlpha, &CFNumber::new_f64(0.0)) };
    let source = window_list(&rows);
    let wanted = "app.編輯.e\u{301}";
    let excluded = "app.excluded";
    let later = "app.later";
    let owner = |pid| match pid {
        31 => Some(excluded.to_owned()),
        53 => Some(wanted.to_owned()),
        97 => Some(later.to_owned()),
        _ => None,
    };
    let unfiltered = WindowFilter::default();
    let excluding_bundle = WindowFilter {
        excluded_owner_application_identifiers: [excluded.to_owned()].into(),
        ..WindowFilter::default()
    };
    let requiring_bundle = WindowFilter {
        included_owner_application_identifiers: [excluded, wanted, later].map(str::to_owned).into(),
        ..excluding_bundle.clone()
    };
    for (selection, filter, expected, expected_pids) in [
        (Selection::All, &unfiltered, None, &[17][..]),
        (Selection::First, &excluding_bundle, None, &[17]),
        (
            Selection::First,
            &requiring_bundle,
            Some(wanted),
            &[17, 31, 53],
        ),
        (Selection::Window(42), &unfiltered, Some(wanted), &[53]),
        (Selection::Window(1), &unfiltered, None, &[]),
    ] {
        let query = Query::new(selection, filter);
        let full = project(query, &rows, owner, |_, _| {
            panic!("an unpositioned query must not transform a point")
        });
        let owners = RefCell::new(Vec::new());
        let identifier = unsafe {
            query.project_first_owner_bundle_identifier(source.as_opaque(), |pid| {
                owners.borrow_mut().push(pid);
                owner(pid)
            })
        };
        assert_eq!(identifier.as_deref(), expected);
        assert_eq!(
            identifier,
            full.into_iter()
                .next()
                .and_then(|row| row.owner_bundle_identifier)
        );
        assert_eq!(*owners.borrow(), expected_pids);
    }
}

#[test]
fn exact_and_topmost_queries_stop_resolving_owners_at_the_match() {
    let rows = [
        window(41, 123, 0, FRAME),
        window(42, 456, 0, FRAME),
        window(42, 789, 0, FRAME),
    ];
    let filter = WindowFilter::default();
    for (selection, expected) in [(Selection::First, 123), (Selection::Window(42), 456)] {
        let owners = RefCell::new(Vec::new());
        let snapshots = project(
            Query::new(selection, &filter),
            &rows,
            |pid| {
                owners.borrow_mut().push(pid);
                None
            },
            |_, _| panic!("an unpositioned query must not transform a point"),
        );
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].owner_process_identifier, expected);
        assert_eq!(*owners.borrow(), [expected]);
    }
}

#[test]
fn snapshots_own_exact_utf8_and_distinguish_empty_and_absent_metadata() {
    let owner = "窓 Café";
    let title = "編集\0e\u{301} 👩🏽‍💻";
    let identifier = "app.編輯.e\u{301}";
    let rows = [window(456, 123, 0, FRAME), window(321, 789, 0, FRAME)];
    unsafe {
        rows[0].set(kCGWindowOwnerName, &CFString::from_str(owner));
        rows[0].set(kCGWindowName, &CFString::from_str(title));
        rows[1].set(kCGWindowOwnerName, &CFString::from_str(""));
    }
    let filter = WindowFilter::default();
    let snapshots = project(
        Query::new(Selection::All, &filter),
        &rows,
        |pid| (pid == 123).then(|| identifier.to_owned()),
        |_, _| panic!("an unpositioned query must not transform a point"),
    );
    drop(rows);
    assert_eq!(snapshots.len(), 2);
    assert_eq!(snapshots[0].owner_name.as_deref(), Some(owner));
    assert_eq!(snapshots[0].title.as_deref(), Some(title));
    assert_eq!(
        snapshots[0].owner_bundle_identifier.as_deref(),
        Some(identifier)
    );
    assert_eq!(snapshots[1].owner_name.as_deref(), Some(""));
    assert_eq!(snapshots[1].title, None);
    assert_eq!(snapshots[1].owner_bundle_identifier, None);
}

#[test]
fn each_selection_uses_the_expected_default_window_list() {
    let on_screen =
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    for selection in [
        Selection::All,
        Selection::First,
        Selection::AtPoint { x: 4.0, y: 5.0 },
    ] {
        let (options, relative) = selection.default_list_options();
        assert_eq!(options.bits(), on_screen.bits());
        assert_eq!(relative, 0);
    }

    let including_window =
        CGWindowListOption::OptionIncludingWindow | CGWindowListOption::ExcludeDesktopElements;
    let (options, relative) = Selection::Window(42).default_list_options();
    assert_eq!(options.bits(), including_window.bits());
    assert_eq!(relative, 42);
}
