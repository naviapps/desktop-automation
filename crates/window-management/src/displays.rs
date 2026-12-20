use crate::{Rect, exact_geometry::ExactRect};
use std::{cell::LazyCell, cmp::Ordering};
/// Immutable display metadata. The identifier belongs to its native platform.
#[derive(Debug, Clone, Copy)]
pub struct Display {
    /// Full display area.
    pub frame: Rect,
    /// Usable area excluding native system surfaces.
    pub visible_frame: Rect,
    /// Native display identifier when present (zero is valid).
    pub identifier: Option<u64>,
    /// Whether this is the primary display.
    pub is_main: bool,
}
/// Native-independent display selection request.
#[derive(Debug, Clone, Copy)]
pub enum DisplayQuery {
    Main,
    /// Greatest positive overlap with the window. Equal areas prefer center containment,
    /// then stable display order. Zero-sized windows use center containment alone.
    ContainingWindow(Rect),
    Point(f64, f64),
    Identifier(u64),
    OrderedIndex(i64),
}

fn containing_window(displays: &[Display], window: Rect) -> Option<usize> {
    let window = window.normalized();
    if window.width == 0.0 || window.height == 0.0 {
        let center = ExactRect::from_normalized(window).floored_center();
        return first_matching(displays, |d| {
            ExactRect::from_normalized(d.frame.normalized()).contains_point(&center)
        });
    }

    let mut overlaps = displays.iter().enumerate().filter_map(|(index, display)| {
        let frame = display.frame.normalized();
        window.overlaps_normalized(frame).then_some((index, frame))
    });
    let first = overlaps.next()?;
    // The exact overlap predicate is enough when only one display overlaps.
    let Some(second) = overlaps.next() else {
        return Some(first.0);
    };

    let exact_window = &LazyCell::new(|| ExactRect::from_normalized(window));
    // Center containment matters only for equal positive areas. Compute the
    // center once and defer each display's containment check to such a tie.
    let center = &LazyCell::new(|| exact_window.floored_center());
    [first, second]
        .into_iter()
        .chain(overlaps)
        .filter_map(|(index, frame)| {
            let frame = ExactRect::from_normalized(frame);
            let area = exact_window.overlap_area(&frame)?;
            let contains_center = LazyCell::new(move || frame.contains_point(center));
            Some((index, area, contains_center))
        })
        .max_by(|(a, a_area, a_center), (b, b_area, b_center)| {
            a_area
                .cmp(b_area)
                .then_with(|| LazyCell::force(a_center).cmp(LazyCell::force(b_center)))
                .then_with(|| compare_order(displays, *b, *a))
        })
        .map(|(index, _, _)| index)
}

fn compare_order(displays: &[Display], a: usize, b: usize) -> Ordering {
    let left = &displays[a];
    let right = &displays[b];
    let x = left.frame.normalized();
    let y = right.frame.normalized();
    (x.x, x.y, x.width, x.height)
        .partial_cmp(&(y.x, y.y, y.width, y.height))
        .expect("normalized display frames are finite")
        .then_with(|| left.identifier.is_none().cmp(&right.identifier.is_none()))
        .then_with(|| left.identifier.cmp(&right.identifier))
        .then_with(|| a.cmp(&b))
}

pub(crate) fn first_matching(
    displays: &[Display],
    mut matches: impl FnMut(&Display) -> bool,
) -> Option<usize> {
    displays
        .iter()
        .enumerate()
        .filter(|(_, display)| matches(display))
        .min_by(|(a, _), (b, _)| compare_order(displays, *a, *b))
        .map(|(index, _)| index)
}

/// Stable left-to-right, then increasing-y order, followed by size and identifier.
/// Absent identifiers sort last. Signed zeros compare as equal coordinates.
pub fn ordered_indices(displays: &[Display]) -> Vec<usize> {
    let mut indices: Vec<_> = (0..displays.len()).collect();
    indices.sort_unstable_by(|&a, &b| compare_order(displays, a, b));
    indices
}

pub(crate) fn adjacent_display(displays: &[Display], current: usize, previous: bool) -> usize {
    let compare = |a, b| {
        if previous {
            compare_order(displays, b, a)
        } else {
            compare_order(displays, a, b)
        }
    };
    // Prefer a successor in the requested direction. If there is none, wrap to its start.
    (0..displays.len())
        .map(|index| (!compare(current, index).is_lt(), index))
        .min_by(|&(a_wraps, a), &(b_wraps, b)| a_wraps.cmp(&b_wraps).then_with(|| compare(a, b)))
        .expect("the current display is present")
        .1
}

/// Return an index into the original slice. Fallback selects the first ordered display only when requested.
pub fn select_display(displays: &[Display], target: DisplayQuery, fallback: bool) -> Option<usize> {
    let selected = match target {
        DisplayQuery::Main => first_matching(displays, |d| d.is_main),
        DisplayQuery::ContainingWindow(rect) => containing_window(displays, rect),
        DisplayQuery::Point(x, y) => first_matching(displays, |d| d.frame.contains(x, y)),
        DisplayQuery::Identifier(id) => first_matching(displays, |d| d.identifier == Some(id)),
        DisplayQuery::OrderedIndex(0) => first_matching(displays, |_| true),
        DisplayQuery::OrderedIndex(index) => usize::try_from(index)
            .ok()
            .filter(|&index| index < displays.len())
            .map(|rank| {
                let mut indices: Vec<_> = (0..displays.len()).collect();
                let (_, selected, _) =
                    indices.select_nth_unstable_by(rank, |&a, &b| compare_order(displays, a, b));
                *selected
            }),
    };
    if selected.is_none() && fallback {
        return first_matching(displays, |_| true);
    }
    selected
}
/// Return the index in stable display order containing a point, without fallback.
pub fn index_containing_point(displays: &[Display], x: f64, y: f64) -> Option<usize> {
    let selected = first_matching(displays, |d| d.frame.contains(x, y))?;
    Some(
        (0..displays.len())
            .filter(|&index| compare_order(displays, index, selected).is_lt())
            .count(),
    )
}
/// Wrap a signed starting index in either direction, with no result for an empty display list.
pub fn adjacent_index(index: i64, previous: bool, count: i64) -> Option<usize> {
    if count <= 0 {
        return None;
    }
    let index = index.rem_euclid(count);
    Some(if previous {
        if index == 0 { count - 1 } else { index - 1 }
    } else if index == count - 1 {
        0
    } else {
        index + 1
    } as usize)
}
