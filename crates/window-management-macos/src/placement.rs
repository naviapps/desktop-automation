use std::fmt;

use objc2::{MainThreadMarker, rc::autoreleasepool};
use objc2_app_kit::NSScreen;
use objc2_core_foundation::CGRect;
use objc2_core_graphics::{CGRectGetMaxY, CGRectStandardize};
use objc2_foundation::{NSNumber, ns_string};
use window_management::{
    Display, DisplayTarget, MoveRequest, PlacementRequest, Rect, movement_plan, placement_frame,
};

use crate::accessibility::{
    AccessibilityError, FrameWindow, captured_frame, focused_window, write_captured_frame,
};
use crate::{CapturedWindow, cg_rect, rect};

/// Choose what to do if the requested display cannot be identified.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DisplayFallback {
    None,
    FirstDisplay,
}

/// Failure during display selection or the indicated Accessibility operation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WindowPlacementError {
    DisplayNotFound(DisplayTarget),
    ReadFrame(AccessibilityError),
    SetFrame(AccessibilityError),
}

impl fmt::Display for WindowPlacementError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DisplayNotFound(target) => write!(f, "Display {target:?} is unavailable"),
            Self::ReadFrame(error) => write!(f, "Could not read the focused window frame: {error}"),
            Self::SetFrame(error) => write!(f, "Could not set the focused window frame: {error}"),
        }
    }
}

impl std::error::Error for WindowPlacementError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::DisplayNotFound(_) => None,
            Self::ReadFrame(error) | Self::SetFrame(error) => Some(error),
        }
    }
}

/// Places the focused window via Accessibility on the main thread.
///
/// Display point targets use the primary display's top-left origin. Explicit
/// display targets require no frame read. For a containing-display request, the
/// captured window's size is changed only if the requested size differs.
pub fn place_focused_window(
    main: MainThreadMarker,
    request: PlacementRequest,
    fallback: DisplayFallback,
) -> Result<(), WindowPlacementError> {
    execute(FrameRequest::Place(request), main, fallback)
}

/// Places the exact window returned by Accessibility hit testing.
///
/// The input uses the primary display's top-left origin. The operation sets a
/// 0.2-second messaging timeout on the supplied element, reads its position and
/// size together, and writes only changed attributes. The caller checks the
/// application identity before performing deferred placement.
pub fn place_window(
    main: MainThreadMarker,
    window: &CapturedWindow,
    request: PlacementRequest,
    fallback: DisplayFallback,
) -> Result<(), WindowPlacementError> {
    let current = captured_frame(&window.element).map_err(WindowPlacementError::ReadFrame)?;
    let destination = placement_frame(
        request,
        current,
        &displays(main),
        fallback == DisplayFallback::FirstDisplay,
    )
    .ok_or(WindowPlacementError::DisplayNotFound(request.display))?;
    write_captured_frame(&window.element, current, destination)
        .map_err(WindowPlacementError::SetFrame)
}

/// Moves the focused window to the adjacent display via Accessibility on the main thread.
///
/// The read and writes use one captured window. A window already on the only
/// display keeps its current frame.
pub fn move_focused_window(
    main: MainThreadMarker,
    request: MoveRequest,
    fallback: DisplayFallback,
) -> Result<(), WindowPlacementError> {
    execute(FrameRequest::Move(request), main, fallback)
}

#[derive(Clone, Copy)]
enum FrameRequest {
    Place(PlacementRequest),
    Move(MoveRequest),
}

fn execute(
    request: FrameRequest,
    main: MainThreadMarker,
    fallback: DisplayFallback,
) -> Result<(), WindowPlacementError> {
    execute_frame_request(
        request,
        &displays(main),
        fallback == DisplayFallback::FirstDisplay,
        || focused_window(main),
    )
}

fn execute_frame_request<W: FrameWindow>(
    request: FrameRequest,
    displays: &[Display],
    fallback: bool,
    capture: impl FnOnce() -> Result<W, AccessibilityError>,
) -> Result<(), WindowPlacementError> {
    let display = match request {
        FrameRequest::Place(request) => request.display,
        FrameRequest::Move(_) => DisplayTarget::ContainingWindow {},
    };
    let missing = WindowPlacementError::DisplayNotFound(display);
    if displays.is_empty() {
        return Err(missing);
    }
    if let FrameRequest::Place(request) = request
        && !matches!(request.display, DisplayTarget::ContainingWindow {})
    {
        let frame =
            placement_frame(request, rect(CGRect::ZERO), displays, fallback).ok_or(missing)?;
        let window = capture().map_err(WindowPlacementError::SetFrame)?;
        return window
            .write_frame(frame, true)
            .map_err(WindowPlacementError::SetFrame);
    }
    let window = capture().map_err(WindowPlacementError::ReadFrame)?;
    let current = window
        .read_frame()
        .map_err(WindowPlacementError::ReadFrame)?;
    let frame = match request {
        FrameRequest::Place(request) => {
            Some(placement_frame(request, current, displays, fallback).ok_or(missing)?)
        }
        FrameRequest::Move(request) => movement_plan(request, current, displays, fallback)
            .ok_or(missing)?
            .frame_to_write(current),
    };
    if let Some(frame) = frame {
        let resize =
            CGRectStandardize(cg_rect(frame)).size != CGRectStandardize(cg_rect(current)).size;
        window
            .write_frame(frame, resize)
            .map_err(WindowPlacementError::SetFrame)?;
    }
    Ok(())
}

fn displays(main: MainThreadMarker) -> Vec<Display> {
    autoreleasepool(|_| {
        let screens = NSScreen::screens(main);
        let Some(primary) = screens.firstObject() else {
            return Vec::new();
        };
        let top = CGRectGetMaxY(cg_rect(rect(primary.frame()).normalized()));
        screens
            .iter()
            .enumerate()
            .map(|(index, screen)| {
                let identifier = screen
                    .deviceDescription()
                    .objectForKey(ns_string!("NSScreenNumber"))
                    .and_then(|value| value.downcast::<NSNumber>().ok())
                    .map(|number| u64::from(number.unsignedIntValue()));
                Display {
                    frame: accessibility_coordinates(screen.frame(), top),
                    visible_frame: accessibility_coordinates(screen.visibleFrame(), top),
                    identifier,
                    is_main: index == 0,
                }
            })
            .collect()
    })
}

fn accessibility_coordinates(frame: CGRect, top: f64) -> Rect {
    let mut frame = rect(frame).normalized();
    frame.y = top - CGRectGetMaxY(cg_rect(frame));
    frame.normalized()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use window_management::{CycleDirection, DisplayArea, Placement};

    #[derive(Debug, PartialEq)]
    enum Event {
        Capture,
        Read,
        Write(Rect, bool),
    }

    struct TestWindow<'a> {
        current: Rect,
        events: &'a RefCell<Vec<Event>>,
    }

    impl FrameWindow for TestWindow<'_> {
        fn read_frame(&self) -> Result<Rect, AccessibilityError> {
            self.events.borrow_mut().push(Event::Read);
            Ok(self.current)
        }

        fn write_frame(&self, frame: Rect, resize: bool) -> Result<(), AccessibilityError> {
            self.events.borrow_mut().push(Event::Write(frame, resize));
            Ok(())
        }
    }

    fn frame(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn display(x: f64) -> Display {
        Display {
            frame: frame(x, 0.0, 100.0, 100.0),
            visible_frame: frame(x, 10.0, 100.0, 90.0),
            identifier: Some(x as u64),
            is_main: x == 0.0,
        }
    }

    fn place(display: DisplayTarget) -> FrameRequest {
        FrameRequest::Place(PlacementRequest {
            placement: Placement::Fill {},
            display,
            area: DisplayArea::Visible,
            inset: 0.0,
        })
    }

    fn movement() -> FrameRequest {
        FrameRequest::Move(MoveRequest {
            direction: CycleDirection::Next,
            preserves_relative_position: true,
        })
    }

    fn run(
        request: FrameRequest,
        displays: &[Display],
        current: Rect,
        fallback: bool,
    ) -> (Result<(), WindowPlacementError>, Vec<Event>) {
        let events = RefCell::new(Vec::new());
        let result = execute_frame_request(request, displays, fallback, || {
            events.borrow_mut().push(Event::Capture);
            Ok(TestWindow {
                current,
                events: &events,
            })
        });
        (result, events.into_inner())
    }

    #[test]
    fn containing_placement_captures_once_and_resizes_only_if_size_changes() {
        let left = display(0.0);
        let request = place(DisplayTarget::ContainingWindow {});
        let source = frame(0.0, 0.0, 100.0, 90.0);
        let destination = left.visible_frame;
        assert_eq!(
            run(request, &[left], source, false),
            (
                Ok(()),
                vec![
                    Event::Capture,
                    Event::Read,
                    Event::Write(destination, false)
                ]
            )
        );
        let smaller = frame(0.0, 0.0, 70.0, 60.0);
        assert_eq!(
            run(request, &[left], smaller, false),
            (
                Ok(()),
                vec![Event::Capture, Event::Read, Event::Write(destination, true)]
            )
        );
    }

    #[test]
    fn explicit_display_placement_skips_read_and_always_requests_size() {
        let left = display(0.0);
        let current = left.visible_frame;
        assert_eq!(
            run(place(DisplayTarget::Main {}), &[left], current, false),
            (Ok(()), vec![Event::Capture, Event::Write(current, true)])
        );
        let missing = DisplayTarget::DisplayIdentifier {
            display_identifier: 42,
        };
        assert_eq!(
            run(place(missing), &[left], current, false),
            (Err(WindowPlacementError::DisplayNotFound(missing)), vec![])
        );
        assert_eq!(
            run(place(missing), &[left], current, true),
            (Ok(()), vec![Event::Capture, Event::Write(current, true)])
        );
    }

    #[test]
    fn movement_leaves_one_unchanged_display_and_moves_once_across_two() {
        let left = display(0.0);
        let right = display(100.0);
        let source = frame(10.0, 20.0, 40.0, 30.0);
        assert_eq!(
            run(movement(), &[left], source, false),
            (Ok(()), vec![Event::Capture, Event::Read])
        );
        assert_eq!(
            run(movement(), &[left, right], source, false),
            (
                Ok(()),
                vec![
                    Event::Capture,
                    Event::Read,
                    Event::Write(frame(110.0, 20.0, 40.0, 30.0), false)
                ]
            )
        );
    }

    #[test]
    fn missing_displays_and_lookup_failures_keep_operation_phase() {
        let missing = DisplayTarget::ContainingWindow {};
        assert_eq!(
            run(movement(), &[], frame(1.0, 1.0, 10.0, 10.0), false),
            (Err(WindowPlacementError::DisplayNotFound(missing)), vec![])
        );
        let error = AccessibilityError::AccessibilityNotTrusted;
        let capture = || -> Result<TestWindow<'static>, AccessibilityError> { Err(error) };
        let displays = [display(0.0)];
        assert_eq!(
            execute_frame_request(movement(), &displays, false, capture),
            Err(WindowPlacementError::ReadFrame(error))
        );
        assert_eq!(
            execute_frame_request(place(DisplayTarget::Main {}), &displays, false, capture),
            Err(WindowPlacementError::SetFrame(error))
        );
    }

    #[test]
    fn display_conversion_uses_same_primary_top_instead_of_each_screen_origin() {
        let upper = cg_rect(frame(-10.0, 100.0, 100.0, 90.0));
        let visible = cg_rect(frame(-10.0, 110.0, 100.0, 70.0));
        assert_eq!(
            accessibility_coordinates(upper, 100.0),
            frame(-10.0, -90.0, 100.0, 90.0)
        );
        assert_eq!(
            accessibility_coordinates(visible, 100.0),
            frame(-10.0, -80.0, 100.0, 70.0)
        );
    }
}
