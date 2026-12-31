#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![warn(missing_docs)]

mod displays;
mod geometry;
#[cfg(all(feature = "native", target_os = "macos"))]
pub mod macos;
mod requests;
mod serde_object;
mod snapshots;
#[cfg(all(feature = "native", windows))]
pub mod windows;
#[cfg(all(feature = "native", test, not(windows)))]
mod windows;
pub use displays::{
    Display, DisplayFallback, DisplayQuery, adjacent_index, index_containing_point,
    ordered_indices, select_display,
};
pub use geometry::{Placement, Rect, center_preserving_size, preserving_relative_position};
pub use requests::{
    CycleDirection, DisplayArea, DisplayTarget, MovePlan, MoveRequest, PlacementRequest,
    move_frame, move_plan, normalized_inset, placement_frame, placement_frame_rounding_grid_edges,
};
pub use snapshots::{FilterMatch, WindowFilter};
