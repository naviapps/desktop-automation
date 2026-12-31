use crate::Rect;
use std::cmp::Ordering;
/// Immutable display metadata. The identifier belongs to its native platform.
#[derive(Debug, Clone, Copy)]
pub struct Display {
    /// Full display area.
    pub frame: Rect,
    /// Usable area excluding native system surfaces.
    pub visible_frame: Rect,
    /// Native display identifier when present (zero is valid). The OS can
    /// invalidate or reuse it when the display configuration changes.
    pub identifier: Option<u64>,
    /// Whether this is the primary display.
    pub is_main: bool,
}
/// What to do when the requested display does not exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DisplayFallback {
    /// Report the missing display.
    #[default]
    None,
    /// Use the first display in [`ordered_indices`].
    FirstDisplay,
}
/// Native-independent display selection request.
#[derive(Debug, Clone, Copy)]
pub enum DisplayQuery {
    /// The display marked as main.
    Main,
    /// Greatest positive overlap with the window. Equal areas prefer center containment,
    /// then stable display order. Zero-sized windows use center containment alone.
    ContainingWindow(Rect),
    /// The display that contains a point.
    Point(f64, f64),
    /// The display with an identifier.
    Identifier(u64),
    /// A display by its position in [`ordered_indices`], starting at zero.
    OrderedIndex(i64),
}

fn containing_window(displays: &[Display], window: Rect) -> Option<usize> {
    let window = window.normalized();
    let center = (
        window.x + window.width / 2.0,
        window.y + window.height / 2.0,
    );
    if window.width == 0.0 || window.height == 0.0 {
        return first_matching(displays, |d| d.frame.contains(center.0, center.1));
    }

    displays
        .iter()
        .enumerate()
        .filter_map(|(index, display)| {
            let frame = display.frame.normalized();
            let width =
                (window.x + window.width).min(frame.x + frame.width) - window.x.max(frame.x);
            let height =
                (window.y + window.height).min(frame.y + frame.height) - window.y.max(frame.y);
            let area = width * height;
            (width > 0.0 && height > 0.0 && area.is_finite() && area > 0.0).then_some((index, area))
        })
        .max_by(|(a, a_area), (b, b_area)| {
            a_area
                .total_cmp(b_area)
                .then_with(|| {
                    displays[*a]
                        .frame
                        .contains(center.0, center.1)
                        .cmp(&displays[*b].frame.contains(center.0, center.1))
                })
                .then_with(|| compare_order(displays, *b, *a))
        })
        .map(|(index, _)| index)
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
pub fn select_display(
    displays: &[Display],
    target: DisplayQuery,
    fallback: DisplayFallback,
) -> Option<usize> {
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
    if selected.is_none() && fallback == DisplayFallback::FirstDisplay {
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
