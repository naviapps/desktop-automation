use crate::displays::{adjacent_display, first_matching};
use crate::{
    Display, DisplayFallback, DisplayQuery, Placement, Rect, center_preserving_size,
    preserving_relative_position, select_display,
};
use serde::{Deserialize, Serialize};

crate::serde_object::object_serde! {
    "DisplayTarget";
    #[serde(
        tag = "kind",
        rename_all = "kebab-case",
        rename_all_fields = "camelCase",
        deny_unknown_fields
    )]
    /// Persistable selection rule. Identifiers belong to their platform and are not portable IDs.
    #[derive(Debug, Clone, Copy, PartialEq, Serialize)]
    pub enum DisplayTarget {
        /// The main display.
        Main {},
        /// Greatest positive window overlap, with the same tie and zero-size rules as DisplayQuery.
        ContainingWindow {},
        /// The display that contains a point.
        Point {
            /// Horizontal position.
            x: f64,
            /// Vertical position.
            y: f64,
        },
        /// The display with an identifier.
        DisplayIdentifier {
            /// The identifier of the platform.
            display_identifier: u64,
        },
        /// A display by its position in [`ordered_indices`](crate::ordered_indices).
        OrderedIndex {
            /// The position, starting at zero.
            ordered_index: i64,
        },
    }
}
impl DisplayTarget {
    /// Replaces coordinates that are not finite with zero, and negative positions with the first.
    pub fn normalized(self) -> Self {
        match self {
            Self::Point { x, y } => Self::Point {
                x: finite(x),
                y: finite(y),
            },
            Self::OrderedIndex { ordered_index } => Self::OrderedIndex {
                ordered_index: ordered_index.max(0),
            },
            _ => self,
        }
    }
    /// Supply the current window only when resolving a request, not when persisting one.
    pub fn target(self, window: Rect) -> DisplayQuery {
        match self.normalized() {
            Self::Main {} => DisplayQuery::Main,
            Self::ContainingWindow {} => DisplayQuery::ContainingWindow(window),
            Self::Point { x, y } => DisplayQuery::Point(x, y),
            Self::DisplayIdentifier { display_identifier } => {
                DisplayQuery::Identifier(display_identifier)
            }
            Self::OrderedIndex { ordered_index } => DisplayQuery::OrderedIndex(ordered_index),
        }
    }
}
impl Default for DisplayTarget {
    fn default() -> Self {
        Self::ContainingWindow {}
    }
}
fn finite(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}
/// Canonical inset for stored requests. Non-finite and negative inputs become zero.
pub fn normalized_inset(value: f64) -> f64 {
    finite(value).max(0.0)
}

/// The part of a display to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DisplayArea {
    /// The whole display.
    Full,
    /// The part that the menu bar, Dock and taskbar leave free.
    #[default]
    Visible,
}

crate::serde_object::object_serde! {
    "PlacementRequest";
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    /// Reusable placement request. Call `normalized` before serializing untrusted direct values.
    /// Serde rejects unknown fields and explicit nulls; omitted optional fields take these defaults.
    #[derive(Debug, Clone, Copy, PartialEq, Serialize)]
    pub struct PlacementRequest {
        /// The size and position within the area.
        pub placement: Placement,
        // The versioned storage key is independent of the public API's display terminology.
        /// The display to place the window on.
        #[serde(default, rename = "screen")]
        pub display: DisplayTarget,
        /// The part of the display to use.
        #[serde(default)]
        pub area: DisplayArea,
        /// The margin around the window.
        #[serde(default)]
        pub inset: f64,
    }
}
impl PlacementRequest {
    /// Normalizes the placement, display and margin.
    pub fn normalized(self) -> Self {
        Self {
            placement: self.placement.normalized(),
            display: self.display.normalized(),
            area: self.area,
            inset: normalized_inset(self.inset),
        }
    }
}

/// A direction through the displays in [`ordered_indices`](crate::ordered_indices).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CycleDirection {
    /// The next display. After the last comes the first.
    Next,
    /// The previous display. Before the first comes the last.
    Previous,
}
fn default_true() -> bool {
    true
}
crate::serde_object::object_serde! {
    "MoveRequest";
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    /// A move to another display.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
    pub struct MoveRequest {
        /// Which display to move to.
        pub direction: CycleDirection,
        /// Whether to keep the relative position. If not, the window is centered.
        #[serde(default = "default_true")]
        pub preserves_relative_position: bool,
    }
}

/// Resolve a complete placement without querying an OS. A missing target remains explicit.
pub fn placement_frame(
    request: PlacementRequest,
    window: Rect,
    displays: &[Display],
    fallback: DisplayFallback,
) -> Option<Rect> {
    placement_frame_with_grid_rounding(request, window, displays, fallback, false)
}

/// Round the edges of a grid placement in physical pixels. Neighboring cells
/// share a boundary and subpixel cells may have zero extent. Fill and centered
/// placements retain continuous geometry.
pub fn placement_frame_rounding_grid_edges(
    request: PlacementRequest,
    window: Rect,
    displays: &[Display],
    fallback: DisplayFallback,
) -> Option<Rect> {
    placement_frame_with_grid_rounding(request, window, displays, fallback, true)
}

fn placement_frame_with_grid_rounding(
    request: PlacementRequest,
    window: Rect,
    displays: &[Display],
    fallback: DisplayFallback,
    round_grid_edges: bool,
) -> Option<Rect> {
    let index = select_display(displays, request.display.target(window), fallback)?;
    let selected = &displays[index];
    let area = match request.area {
        DisplayArea::Full => selected.frame,
        DisplayArea::Visible => selected.visible_frame,
    };
    Some(request.placement.frame_with_grid_rounding(
        area,
        normalized_inset(request.inset),
        round_grid_edges,
    ))
}

/// Resolve an adjacent-display move in the same coordinate space as the supplied display frames.
/// The source uses the same greatest-overlap selection as a containing-window placement.
/// A window already on the only display keeps its normalized frame.
pub fn move_frame(
    request: MoveRequest,
    window: Rect,
    displays: &[Display],
    fallback: DisplayFallback,
) -> Option<Rect> {
    move_plan(request, window, displays, fallback).map(|plan| plan.frame)
}

/// A resolved adjacent-display move and its native frame-write decision.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MovePlan {
    /// Resolved frame in the same coordinate space as the input displays.
    pub frame: Rect,
    only_display: bool,
}

impl MovePlan {
    /// Returns the frame to write. The adapter supplies the current frame in the
    /// representation its native operation compares. An equal frame still
    /// requests a write when cycling across multiple displays.
    pub fn frame_to_write(self, current: Rect) -> Option<Rect> {
        (!self.only_display || self.frame != current).then_some(self.frame)
    }
}

/// Resolve an adjacent-display move without issuing a native frame write.
pub fn move_plan(
    request: MoveRequest,
    window: Rect,
    displays: &[Display],
    fallback: DisplayFallback,
) -> Option<MovePlan> {
    let target = DisplayQuery::ContainingWindow(window);
    let only_display = displays.len() == 1;
    let source = match select_display(displays, target, DisplayFallback::None) {
        Some(_) if only_display => {
            return Some(MovePlan {
                frame: window.normalized(),
                only_display,
            });
        }
        Some(index) => index,
        None if fallback == DisplayFallback::FirstDisplay => first_matching(displays, |_| true)?,
        None => return None,
    };
    let next = adjacent_display(
        displays,
        source,
        request.direction == CycleDirection::Previous,
    );
    let from = displays[source].visible_frame;
    let to = displays[next].visible_frame;
    let frame = if request.preserves_relative_position {
        preserving_relative_position(window, from, to)
    } else {
        center_preserving_size(window, to)
    };
    Some(MovePlan {
        frame,
        only_display,
    })
}
