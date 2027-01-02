//! The saved window inputs. Installed applications hold them, so their names and limits stay as they
//! are, whatever `window-management` calls them.

use crate::serde_object::{Object, object_serde};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A position and size within an area of a display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Placement {
    /// The whole area.
    Fill,
    /// One or more cells of a grid.
    Grid {
        /// The number of columns.
        columns: i64,
        /// The number of rows.
        rows: i64,
        /// The first column, starting at zero on the left.
        column: i64,
        /// The first row, starting at zero at the top.
        row: i64,
        /// How many columns to cover.
        column_span: i64,
        /// How many rows to cover.
        row_span: i64,
    },
    /// The center of the area.
    Centered {
        /// The share of the width to use, from 0 to 1.
        width_ratio: f64,
        /// The share of the height to use, from 0 to 1.
        height_ratio: f64,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(
    remote = "Placement",
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum PlacementForm {
    // Braces make Serde reject extra fields, which it ignores for a unit variant.
    Fill {},
    Grid {
        columns: i64,
        rows: i64,
        column: i64,
        row: i64,
        column_span: i64,
        row_span: i64,
    },
    Centered {
        width_ratio: f64,
        height_ratio: f64,
    },
}

/// Which display to use.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum DisplayTarget {
    /// The main display.
    Main,
    /// The display that shows the largest part of the window.
    #[default]
    ContainingWindow,
    /// The display that contains a point.
    Point {
        /// The horizontal position.
        x: f64,
        /// The vertical position.
        y: f64,
    },
    /// The display with an identifier.
    DisplayIdentifier {
        /// The `CGDirectDisplayID` on macOS, or the `HMONITOR` on Windows.
        display_identifier: u64,
    },
    /// A display by its position from left to right.
    OrderedIndex {
        /// The position, starting at zero.
        ordered_index: i64,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(
    remote = "DisplayTarget",
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum DisplayTargetForm {
    Main {},
    ContainingWindow {},
    Point { x: f64, y: f64 },
    DisplayIdentifier { display_identifier: u64 },
    OrderedIndex { ordered_index: i64 },
}

macro_rules! saved_as {
    ($($type:ty => $form:ty),* $(,)?) => {$(
        impl Serialize for $type {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                <$form>::serialize(self, serializer)
            }
        }

        impl<'de> Deserialize<'de> for $type {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                <$form>::deserialize(Object(deserializer))
            }
        }
    )*};
}

saved_as! {
    Placement => PlacementForm,
    DisplayTarget => DisplayTargetForm,
}

/// The part of a display to use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DisplayArea {
    /// The whole display.
    Full,
    /// The part that the menu bar, the Dock and the taskbar leave free.
    #[default]
    Visible,
}

object_serde! {
    "PlacementRequest";
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    /// Where to place a window.
    #[derive(Debug, Clone, Copy, PartialEq, Serialize)]
    pub struct PlacementRequest {
        /// The position and size within the area.
        pub placement: Placement,
        /// The display to use. By default, the one that the window is on. The saved form calls it
        /// `screen`.
        #[serde(default, rename = "screen")]
        pub display: DisplayTarget,
        /// The part of the display to use. By default, the visible part.
        #[serde(default)]
        pub area: DisplayArea,
        /// The margin inside the edges of the area. By default, zero.
        #[serde(default)]
        pub inset: f64,
        /// The space between the cells of a grid. By default, zero.
        #[serde(default, skip_serializing_if = "is_zero")]
        pub gap: f64,
    }
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

/// A direction through the displays, from left to right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Direction {
    /// The next display. After the last comes the first.
    Next,
    /// The previous display. Before the first comes the last.
    Previous,
}

object_serde! {
    "MoveRequest";
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    /// How to move a window to another display.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
    pub struct MoveRequest {
        /// Which display to move to.
        pub direction: Direction,
        /// Whether to keep the relative position. If not, the window is centered.
        #[serde(default = "preserves_relative_position")]
        pub preserves_relative_position: bool,
    }
}

fn preserves_relative_position() -> bool {
    true
}

impl Placement {
    fn normalized(self) -> Self {
        match self {
            Self::Fill => Self::Fill,
            Self::Centered {
                width_ratio,
                height_ratio,
            } => Self::Centered {
                width_ratio: share(width_ratio),
                height_ratio: share(height_ratio),
            },
            Self::Grid {
                columns,
                rows,
                column,
                row,
                column_span,
                row_span,
            } => {
                let columns = columns.max(1);
                let rows = rows.max(1);
                let column = column.clamp(0, columns - 1);
                let row = row.clamp(0, rows - 1);
                Self::Grid {
                    columns,
                    rows,
                    column,
                    row,
                    column_span: column_span.clamp(1, columns - column),
                    row_span: row_span.clamp(1, rows - row),
                }
            }
        }
    }
}

impl DisplayTarget {
    fn normalized(self) -> Self {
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
}

impl PlacementRequest {
    /// Clamps every value to its range.
    pub fn normalized(self) -> Self {
        Self {
            placement: self.placement.normalized(),
            display: self.display.normalized(),
            area: self.area,
            inset: finite(self.inset).max(0.0),
            gap: finite(self.gap).max(0.0),
        }
    }
}

fn share(value: f64) -> f64 {
    if value > 0.0 { value.min(1.0) } else { 0.0 }
}

fn finite(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

/// The request with the defaults.
impl From<Placement> for PlacementRequest {
    fn from(placement: Placement) -> Self {
        Self {
            placement,
            display: DisplayTarget::default(),
            area: DisplayArea::default(),
            inset: 0.0,
            gap: 0.0,
        }
    }
}

/// The request that keeps the relative position.
impl From<Direction> for MoveRequest {
    fn from(direction: Direction) -> Self {
        Self {
            direction,
            preserves_relative_position: true,
        }
    }
}

#[cfg(feature = "native")]
mod native {
    use super::*;
    use window_management as windows;

    /// Requests that run through `window-management`.
    impl From<PlacementRequest> for windows::PlacementRequest {
        fn from(request: PlacementRequest) -> Self {
            let request = request.normalized();
            let number = |value: i64| u32::try_from(value).unwrap_or(u32::MAX);
            Self {
                placement: match request.placement {
                    Placement::Fill => windows::Placement::Fill,
                    Placement::Grid {
                        columns,
                        rows,
                        column,
                        row,
                        column_span,
                        row_span,
                    } => windows::Placement::Grid {
                        columns: number(columns),
                        rows: number(rows),
                        column: number(column),
                        row: number(row),
                        column_span: number(column_span),
                        row_span: number(row_span),
                    },
                    Placement::Centered {
                        width_ratio,
                        height_ratio,
                    } => windows::Placement::Resized {
                        anchor: windows::Anchor::Center,
                        width_ratio,
                        height_ratio,
                    },
                },
                display: match request.display {
                    DisplayTarget::Main => windows::DisplayTarget::Main,
                    DisplayTarget::ContainingWindow => windows::DisplayTarget::Current,
                    DisplayTarget::Point { x, y } => windows::DisplayTarget::Point { x, y },
                    DisplayTarget::DisplayIdentifier { display_identifier } => {
                        windows::DisplayTarget::Id(display_identifier)
                    }
                    DisplayTarget::OrderedIndex { ordered_index } => windows::DisplayTarget::Index(
                        usize::try_from(ordered_index).unwrap_or(usize::MAX),
                    ),
                },
                area: match request.area {
                    DisplayArea::Full => windows::DisplayArea::Full,
                    DisplayArea::Visible => windows::DisplayArea::Visible,
                },
                inset: request.inset,
                gap: request.gap,
            }
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    impl MoveRequest {
        pub(crate) fn run(self, window: &windows::Window) -> Result<(), windows::Error> {
            if windows::displays()?.len() == 1 {
                // There is no other display to move to.
                #[cfg(windows)]
                return window.set_minimized(false);
                #[cfg(target_os = "macos")]
                return window.frame().map(drop);
            }
            let display = match self.direction {
                Direction::Next => windows::DisplayTarget::Next,
                Direction::Previous => windows::DisplayTarget::Previous,
            };
            if self.preserves_relative_position {
                return window.move_to_display(display);
            }
            let centered = windows::PlacementRequest {
                display,
                ..windows::Placement::Anchored(windows::Anchor::Center).into()
            };
            #[cfg(windows)]
            {
                window.set_minimized(false)?;
                if window.is_maximized()? {
                    let result = window.place(centered);
                    window.set_maximized(true)?;
                    return result;
                }
            }
            window.place(centered)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_saved_request_runs_as_it_was_meant() {
            let saved = r#"{"placement":{"kind":"grid","columns":9223372036854775807,"rows":2,"column":-4,"row":1,"columnSpan":0,"rowSpan":9},"screen":{"kind":"ordered-index","orderedIndex":-3},"area":"full","inset":4,"gap":2}"#;
            let request: PlacementRequest = serde_json::from_str(saved).unwrap();
            assert_eq!(
                windows::PlacementRequest::from(request),
                windows::PlacementRequest {
                    placement: windows::Placement::Grid {
                        columns: u32::MAX,
                        rows: 2,
                        column: 0,
                        row: 1,
                        column_span: 1,
                        row_span: 1,
                    },
                    display: windows::DisplayTarget::Index(0),
                    area: windows::DisplayArea::Full,
                    inset: 4.0,
                    gap: 2.0,
                }
            );
            for (display, expected) in [
                (DisplayTarget::Main, windows::DisplayTarget::Main),
                (
                    DisplayTarget::ContainingWindow,
                    windows::DisplayTarget::Current,
                ),
                (
                    DisplayTarget::DisplayIdentifier {
                        display_identifier: 7,
                    },
                    windows::DisplayTarget::Id(7),
                ),
            ] {
                let request = PlacementRequest {
                    display,
                    ..Placement::Fill.into()
                };
                let request = windows::PlacementRequest::from(request);
                assert_eq!(request.display, expected);
                assert_eq!(request.placement, windows::Placement::Fill);
                assert_eq!(request.area, windows::DisplayArea::Visible);
            }
        }
    }
}
