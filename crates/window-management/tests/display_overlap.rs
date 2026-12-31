use window_management::*;

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn display(frame: Rect, identifier: u64) -> Display {
    Display {
        frame,
        visible_frame: frame,
        identifier: Some(identifier),
        is_main: false,
    }
}

fn orient(frame: Rect, transpose: bool) -> Rect {
    if transpose {
        rect(frame.y, frame.x, frame.height, frame.width)
    } else {
        frame
    }
}

const FILL_CONTAINING: PlacementRequest = PlacementRequest {
    placement: Placement::Fill {},
    display: DisplayTarget::ContainingWindow {},
    area: DisplayArea::Visible,
    inset: 0.0,
};

#[test]
fn point_index_is_a_position_in_stable_order_not_the_input_index() {
    let right = display(rect(100.0, 0.0, 100.0, 100.0), 2);
    let left = display(rect(0.0, 0.0, 100.0, 100.0), 1);
    let fractional = display(rect(300.0, 0.0, 0.5, 100.0), 3);
    for displays in [[right, fractional, left], [left, fractional, right]] {
        assert_eq!(index_containing_point(&displays, 0.0, 10.0), Some(0));
        assert_eq!(index_containing_point(&displays, 100.0, 10.0), Some(1));
        assert_eq!(index_containing_point(&displays, 300.0, 10.0), Some(2));
        assert_eq!(index_containing_point(&displays, 200.0, 10.0), None);
        assert_eq!(index_containing_point(&displays, f64::NAN, 10.0), None);
    }
    assert_eq!(index_containing_point(&[], 0.0, 0.0), None);
    assert_eq!(
        select_display(
            &[right, left],
            DisplayQuery::Point(100.0, 10.0),
            DisplayFallback::None
        ),
        Some(0)
    );
    let identical_frame = Display {
        identifier: Some(1),
        ..right
    };
    let overlapping = [right, identical_frame];
    assert_eq!(index_containing_point(&overlapping, 100.0, 10.0), Some(0));
    assert_eq!(
        select_display(
            &overlapping,
            DisplayQuery::Point(100.0, 10.0),
            DisplayFallback::None
        ),
        Some(1)
    );
}

#[test]
fn point_queries_and_zero_size_windows_keep_positive_fractional_display_extents() {
    for (frame, point) in [
        (rect(1.0, 1.0, 0.25, 0.125), (1.0, 1.0)),
        (rect(2.0, 0.0, 1.25, 1.0), (3.0, 0.0)),
    ] {
        assert!(frame.contains(point.0, point.1));
        let displays = [display(frame, 1)];
        assert_eq!(
            select_display(
                &displays,
                DisplayQuery::Point(point.0, point.1),
                DisplayFallback::None
            ),
            Some(0)
        );
        assert_eq!(
            select_display(
                &displays,
                DisplayQuery::ContainingWindow(rect(point.0, point.1, 0.0, 0.0)),
                DisplayFallback::None,
            ),
            Some(0)
        );
    }
    let unit = rect(2.0, 0.0, 1.0, 1.0);
    assert!(!unit.contains(3.0, 0.0));
    assert!(!unit.contains(2.0, 1.0));
}

#[test]
fn points_and_overlap_before_maximum_edges() {
    let inside = 0.75;
    for (frame, x, y, window) in [
        (
            rect(-1.0, 0.0, 2.0, 1.0),
            inside,
            0.5,
            rect(inside, 0.5, 1.0, 0.25),
        ),
        (
            rect(0.0, -1.0, 1.0, 2.0),
            0.5,
            inside,
            rect(0.5, inside, 0.25, 1.0),
        ),
    ] {
        let displays = [display(frame, 1)];
        assert!(frame.contains(x, y));
        for query in [
            DisplayQuery::Point(x, y),
            DisplayQuery::ContainingWindow(rect(x, y, 0.0, 0.0)),
            DisplayQuery::ContainingWindow(window),
        ] {
            assert_eq!(
                select_display(&displays, query, DisplayFallback::None),
                Some(0)
            );
        }
    }
}

#[test]
fn placement_and_movement_resolve_a_window_whose_center_is_in_a_display_gap() {
    let left = display(rect(-400.0, -100.0, 200.0, 300.0), 1);
    let right = display(rect(100.0, -100.0, 300.0, 300.0), 2);
    let window = rect(-250.0, -50.0, 450.0, 100.0);
    let displays = [right, left];
    assert_eq!(
        select_display(
            &displays,
            DisplayQuery::ContainingWindow(window),
            DisplayFallback::None
        ),
        Some(0)
    );
    assert_eq!(
        placement_frame(FILL_CONTAINING, window, &displays, DisplayFallback::None),
        Some(right.frame)
    );
    for direction in [CycleDirection::Next, CycleDirection::Previous] {
        assert_eq!(
            move_frame(
                MoveRequest {
                    direction,
                    preserves_relative_position: false
                },
                window,
                &displays,
                DisplayFallback::None,
            ),
            Some(rect(-400.0, 0.0, 200.0, 100.0))
        );
    }
}

#[test]
fn greatest_overlap_wins_even_when_another_display_contains_the_center() {
    let left = display(rect(-400.0, -200.0, 300.0, 400.0), 1);
    let right = display(rect(-100.0, -10.0, 300.0, 20.0), 2);
    let window = rect(-250.0, -100.0, 400.0, 200.0);
    assert_eq!(
        select_display(
            &[right, left],
            DisplayQuery::ContainingWindow(window),
            DisplayFallback::None
        ),
        Some(1)
    );
}

#[test]
fn equal_overlaps_prefer_center_containment_then_stable_display_order() {
    let left = display(rect(-100.0, 0.0, 100.0, 100.0), 1);
    let right = display(rect(0.0, 0.0, 100.0, 100.0), 2);
    assert_eq!(
        select_display(
            &[left, right],
            DisplayQuery::ContainingWindow(rect(-50.0, 0.0, 100.0, 100.0)),
            DisplayFallback::None
        ),
        Some(1)
    );
    let left = display(rect(-200.0, 0.0, 100.0, 100.0), 1);
    let right = display(rect(100.0, 0.0, 100.0, 100.0), 2);
    let window = rect(-150.0, 0.0, 300.0, 100.0);
    assert_eq!(
        select_display(
            &[right, left],
            DisplayQuery::ContainingWindow(window),
            DisplayFallback::None
        ),
        Some(1)
    );
    assert_eq!(
        select_display(
            &[left, right],
            DisplayQuery::ContainingWindow(window),
            DisplayFallback::None
        ),
        Some(0)
    );
}

#[test]
fn positive_subpixel_windows_at_nonzero_origins_keep_their_overlap() {
    let current = display(rect(-100.0, -100.0, 200.0, 200.0), 1);
    let next = display(rect(200.0, -100.0, 200.0, 200.0), 2);
    let displays = [next, current];
    let movement = MoveRequest {
        direction: CycleDirection::Next,
        preserves_relative_position: false,
    };
    for origin in [-1.0, 1.0] {
        for size in [0.125, 0.25] {
            let window = rect(origin, origin, size, size);
            assert_eq!(
                select_display(
                    &displays,
                    DisplayQuery::ContainingWindow(window),
                    DisplayFallback::None
                ),
                Some(1)
            );
            assert_eq!(
                placement_frame(FILL_CONTAINING, window, &displays, DisplayFallback::None),
                Some(current.frame)
            );
            assert_eq!(
                move_frame(movement, window, &displays, DisplayFallback::None),
                Some(rect(300.0 - size / 2.0, -size / 2.0, size, size))
            );
        }
    }
}

#[test]
fn adjacent_edges_require_positive_overlap_on_each_axis() {
    for origin in [-4.0, 0.0] {
        for transpose in [false, true] {
            let frame = orient(rect(origin + 1.0, 0.0, 1.0, 1.0), transpose);
            let displays = [display(frame, 1)];
            for size in [0.75, 1.0, 1.25] {
                let window = orient(rect(origin, 0.0, size, 1.0), transpose);
                assert_eq!(
                    select_display(
                        &displays,
                        DisplayQuery::ContainingWindow(window),
                        DisplayFallback::None
                    ),
                    (size > 1.0).then_some(0)
                );
            }
        }
    }
}

#[test]
fn degenerate_windows_keep_point_semantics_and_empty_displays_do_not_overlap() {
    let empty = display(rect(-100.0, 0.0, 0.0, 100.0), 1);
    let right = display(rect(0.0, -100.0, 100.0, 200.0), 2);
    for window in [rect(25.0, 0.0, 0.0, 0.0), rect(25.0, -50.0, 0.0, 100.0)] {
        assert_eq!(
            select_display(
                &[empty, right],
                DisplayQuery::ContainingWindow(window),
                DisplayFallback::None
            ),
            Some(1)
        );
    }
    assert_eq!(
        select_display(
            &[empty, right],
            DisplayQuery::ContainingWindow(rect(-100.0, 0.0, 100.0, 10.0)),
            DisplayFallback::None
        ),
        None
    );
}

#[test]
fn removed_displays_and_non_overlapping_windows_still_require_explicit_fallback() {
    let remaining = display(rect(-400.0, -100.0, 200.0, 300.0), 1);
    let window = rect(100.0, -50.0, 100.0, 100.0);
    let displays = [remaining];
    for query in [
        DisplayQuery::ContainingWindow(window),
        DisplayQuery::Identifier(2),
    ] {
        assert_eq!(
            select_display(&displays, query, DisplayFallback::None),
            None
        );
        assert_eq!(
            select_display(&displays, query, DisplayFallback::FirstDisplay),
            Some(0)
        );
        assert_eq!(
            select_display(&[], query, DisplayFallback::FirstDisplay),
            None
        );
    }
    let movement = MoveRequest {
        direction: CycleDirection::Next,
        preserves_relative_position: false,
    };
    assert_eq!(
        move_frame(movement, window, &displays, DisplayFallback::None),
        None
    );
    assert_eq!(
        move_frame(movement, window, &displays, DisplayFallback::FirstDisplay),
        Some(rect(-350.0, 0.0, 100.0, 100.0))
    );
}

#[test]
fn reversed_dimensions_use_the_same_normalized_overlap() {
    let left = display(rect(-400.0, -100.0, 200.0, 300.0), 1);
    let right = display(rect(400.0, 200.0, -300.0, -300.0), 2);
    let window = rect(200.0, 50.0, -450.0, -100.0);
    assert_eq!(
        select_display(
            &[right, left],
            DisplayQuery::ContainingWindow(window),
            DisplayFallback::None
        ),
        Some(0)
    );
}
