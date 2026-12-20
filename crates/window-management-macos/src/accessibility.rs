use std::{fmt, ptr::NonNull};

use objc2::MainThreadMarker;
use objc2_application_services::{
    AXCopyMultipleAttributeOptions, AXError, AXIsProcessTrusted, AXUIElement, AXValue, AXValueType,
};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize, ConcreteType,
};
use objc2_core_graphics::CGRectStandardize;
use window_management::Rect;

use crate::{cg_rect, rect};

const POSITION: &str = "AXPosition";
const SIZE: &str = "AXSize";
const MINIMIZED: &str = "AXMinimized";
const FULL_SCREEN: &str = "AXFullScreen";

/// Why a native Accessibility window could not be acquired, read, or changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessibilityError {
    AccessibilityNotTrusted,
    ApplicationUnavailable,
    WindowUnavailable,
    InvalidAccessibilityValue,
    UnsupportedOperation,
    Native(AXError),
}

impl fmt::Display for AccessibilityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AccessibilityNotTrusted => f.write_str("Accessibility access is unavailable"),
            Self::ApplicationUnavailable => f.write_str("The focused application is unavailable"),
            Self::WindowUnavailable => f.write_str("The focused window is unavailable"),
            Self::InvalidAccessibilityValue => {
                f.write_str("Accessibility returned an invalid value")
            }
            Self::UnsupportedOperation => {
                f.write_str("The window does not support the Accessibility operation")
            }
            Self::Native(error) => write!(f, "Accessibility returned error {}", error.0),
        }
    }
}

impl std::error::Error for AccessibilityError {}

pub(super) trait FrameWindow {
    fn read_frame(&self) -> Result<Rect, AccessibilityError>;
    fn write_frame(&self, frame: Rect, resize: bool) -> Result<(), AccessibilityError>;
}

pub(super) struct FocusedWindow(CFRetained<AXUIElement>);

pub(super) fn focused_window(_main: MainThreadMarker) -> Result<FocusedWindow, AccessibilityError> {
    // This query never requests permissions or shows a prompt.
    if !unsafe { AXIsProcessTrusted() } {
        return Err(AccessibilityError::AccessibilityNotTrusted);
    }
    // The binding adopts the owned reference returned by the system.
    let system = unsafe { AXUIElement::new_system_wide() };
    let app = optional_attribute::<AXUIElement>(&system, "AXFocusedApplication")?
        .ok_or(AccessibilityError::ApplicationUnavailable)?;
    let window = optional_attribute(&app, "AXFocusedWindow")?
        .ok_or(AccessibilityError::WindowUnavailable)?;
    Ok(FocusedWindow(window))
}

fn optional_attribute<T: ConcreteType>(
    element: &AXUIElement,
    name: &'static str,
) -> Result<Option<CFRetained<T>>, AccessibilityError> {
    match copied_attribute(element, name) {
        Err(AccessibilityError::Native(AXError::AttributeUnsupported | AXError::NoValue)) => {
            Ok(None)
        }
        result => result,
    }
}

/// A native command for the window that is focused when the request begins.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FocusedWindowCommand {
    Close,
    Minimize,
    ToggleFullScreen,
}

/// Requests a command on one captured Accessibility window from the main thread.
///
/// This function checks authorization without prompting. A successful close or
/// full-screen request means the window accepted it. The application controls
/// when it finishes, including whether it shows a save prompt.
pub fn perform_focused_window_command(
    main: MainThreadMarker,
    command: FocusedWindowCommand,
) -> Result<(), AccessibilityError> {
    perform_window_command(&focused_window(main)?, command)
}

trait CommandWindow {
    type CloseButton;

    fn close_button(&self) -> Result<Option<Self::CloseButton>, AccessibilityError>;
    fn press(&self, button: &Self::CloseButton) -> AXError;
    fn full_screen(&self) -> Result<Option<bool>, AccessibilityError>;
    fn set_boolean(&self, attribute: &'static str, value: bool) -> Result<(), AccessibilityError>;
}

fn perform_window_command(
    window: &impl CommandWindow,
    command: FocusedWindowCommand,
) -> Result<(), AccessibilityError> {
    match command {
        FocusedWindowCommand::Close => {
            let button = window
                .close_button()?
                .ok_or(AccessibilityError::UnsupportedOperation)?;
            match window.press(&button) {
                AXError::ActionUnsupported => Err(AccessibilityError::UnsupportedOperation),
                status => status_result(status),
            }
        }
        FocusedWindowCommand::Minimize => window.set_boolean(MINIMIZED, true),
        FocusedWindowCommand::ToggleFullScreen => {
            let is_full_screen = window
                .full_screen()?
                .ok_or(AccessibilityError::UnsupportedOperation)?;
            window.set_boolean(FULL_SCREEN, !is_full_screen)
        }
    }
}

impl CommandWindow for FocusedWindow {
    type CloseButton = CFRetained<AXUIElement>;

    fn close_button(&self) -> Result<Option<Self::CloseButton>, AccessibilityError> {
        optional_attribute(&self.0, "AXCloseButton")
    }

    fn press(&self, button: &Self::CloseButton) -> AXError {
        // The button is retained by this request until the action returns.
        unsafe { button.perform_action(&CFString::from_static_str("AXPress")) }
    }

    fn full_screen(&self) -> Result<Option<bool>, AccessibilityError> {
        Ok(optional_attribute::<CFBoolean>(&self.0, FULL_SCREEN)?
            .as_deref()
            .map(CFBoolean::value))
    }

    fn set_boolean(&self, attribute: &'static str, value: bool) -> Result<(), AccessibilityError> {
        set_attribute(&self.0, attribute, CFBoolean::new(value))
    }
}

pub(super) fn copied_attribute<T: ConcreteType>(
    element: &AXUIElement,
    name: &'static str,
) -> Result<Option<CFRetained<T>>, AccessibilityError> {
    let mut value: *const CFType = std::ptr::null();
    let attribute = CFString::from_static_str(name);
    // The element, attribute, and output pointer remain valid for this call.
    let status = unsafe { element.copy_attribute_value(&attribute, NonNull::from(&mut value)) };
    if status != AXError::Success {
        return Err(AccessibilityError::Native(status));
    }
    NonNull::new(value.cast_mut())
        .map(|value| {
            // A successful Copy transfers one owned reference, if present.
            let retained = unsafe { CFRetained::from_raw(value) };
            retained
                .downcast()
                .map_err(|_| AccessibilityError::InvalidAccessibilityValue)
        })
        .transpose()
}

impl FrameWindow for FocusedWindow {
    fn read_frame(&self) -> Result<Rect, AccessibilityError> {
        let position = copied_attribute::<AXValue>(&self.0, POSITION)?
            .ok_or(AccessibilityError::InvalidAccessibilityValue)?;
        let origin = point(&position)?;
        let size = copied_attribute::<AXValue>(&self.0, SIZE)?
            .ok_or(AccessibilityError::InvalidAccessibilityValue)?;
        Ok(rect(CGRect::new(origin, dimensions(&size)?)))
    }

    fn write_frame(&self, frame: Rect, resize: bool) -> Result<(), AccessibilityError> {
        write_frame(
            frame,
            resize,
            || is_settable(&self.0, SIZE),
            |name, value| set_attribute(&self.0, name, value),
        )
    }
}

pub(super) fn captured_frame(window: &AXUIElement) -> Result<Rect, AccessibilityError> {
    if !unsafe { AXIsProcessTrusted() } {
        return Err(AccessibilityError::AccessibilityNotTrusted);
    }
    // The timeout applies to the previously captured element.
    status_result(unsafe { window.set_messaging_timeout(0.2) })?;
    read_element_frame(window)
}

pub(super) fn read_element_frame(window: &AXUIElement) -> Result<Rect, AccessibilityError> {
    let position = CFString::from_static_str(POSITION);
    let size = CFString::from_static_str(SIZE);
    let attributes = CFArray::from_objects(&[&*position, &*size]);
    let mut values: *const CFArray = std::ptr::null();
    // The array contains CFStrings and the output pointer remains writable.
    let status = unsafe {
        window.copy_multiple_attribute_values(
            attributes.as_opaque(),
            AXCopyMultipleAttributeOptions::StopOnError,
            NonNull::from(&mut values),
        )
    };
    status_result(status)?;
    let values =
        NonNull::new(values.cast_mut()).ok_or(AccessibilityError::InvalidAccessibilityValue)?;
    // A successful copy transfers an owned array of Core Foundation values.
    let values = unsafe { CFRetained::from_raw(values.cast::<CFArray<CFType>>()) };
    read_frame_values(&values)
}

fn read_frame_values(values: &CFArray<CFType>) -> Result<Rect, AccessibilityError> {
    let invalid = AccessibilityError::InvalidAccessibilityValue;
    if values.len() != 2 {
        return Err(invalid);
    }
    let axis = |index| {
        values
            .get(index)
            .and_then(|value| value.downcast::<AXValue>().ok())
            .ok_or(invalid)
    };
    let position = axis(0)?;
    let size = axis(1)?;
    let size = dimensions(&size)?;
    if size.width <= 0.0 || size.height <= 0.0 {
        return Err(invalid);
    }
    Ok(rect(CGRect::new(point(&position)?, size)))
}

pub(super) fn write_captured_frame(
    window: &AXUIElement,
    current: Rect,
    destination: Rect,
) -> Result<(), AccessibilityError> {
    write_changed_frame(
        current,
        destination,
        |name| is_settable(window, name),
        |name, value| set_attribute(window, name, value),
    )
}

fn is_settable(window: &AXUIElement, name: &'static str) -> Result<bool, AccessibilityError> {
    let name = CFString::from_static_str(name);
    let mut settable = 0;
    // The output pointer remains writable throughout the call.
    let status = unsafe { window.is_attribute_settable(&name, NonNull::from(&mut settable)) };
    status_result(status).map(|()| settable != 0)
}

fn set_attribute(
    window: &AXUIElement,
    name: &'static str,
    value: &CFType,
) -> Result<(), AccessibilityError> {
    let name = CFString::from_static_str(name);
    // The attribute name and typed value remain valid throughout the call.
    status_result(unsafe { window.set_attribute_value(&name, value) })
}

fn status_result(status: AXError) -> Result<(), AccessibilityError> {
    if status == AXError::Success {
        Ok(())
    } else {
        Err(AccessibilityError::Native(status))
    }
}

fn point(value: &AXValue) -> Result<CGPoint, AccessibilityError> {
    let mut point = CGPoint::ZERO;
    // CGPoint has the requested type's output layout.
    if unsafe { value.value(AXValueType::CGPoint, NonNull::from(&mut point).cast()) }
        && point.x.is_finite()
        && point.y.is_finite()
    {
        Ok(point)
    } else {
        Err(AccessibilityError::InvalidAccessibilityValue)
    }
}

fn dimensions(value: &AXValue) -> Result<CGSize, AccessibilityError> {
    let mut size = CGSize::ZERO;
    // CGSize has the requested type's output layout.
    if unsafe { value.value(AXValueType::CGSize, NonNull::from(&mut size).cast()) }
        && size.width.is_finite()
        && size.height.is_finite()
    {
        Ok(size)
    } else {
        Err(AccessibilityError::InvalidAccessibilityValue)
    }
}

fn write_frame(
    frame: Rect,
    resize: bool,
    size_is_settable: impl FnOnce() -> Result<bool, AccessibilityError>,
    set: impl FnMut(&'static str, &AXValue) -> Result<(), AccessibilityError>,
) -> Result<(), AccessibilityError> {
    let frame = CGRectStandardize(cg_rect(frame));
    let position = position_value(frame.origin)?;
    let size = if resize {
        let value = size_value(frame.size)?;
        // A failed capability query is inconclusive. Only a known read-only size blocks the move.
        if size_is_settable() == Ok(false) {
            return Err(AccessibilityError::Native(AXError::AttributeUnsupported));
        }
        Some(value)
    } else {
        None
    };
    write_values(Some(&position), size.as_deref(), set)
}

fn write_changed_frame(
    current: Rect,
    destination: Rect,
    mut settable: impl FnMut(&'static str) -> Result<bool, AccessibilityError>,
    set: impl FnMut(&'static str, &AXValue) -> Result<(), AccessibilityError>,
) -> Result<(), AccessibilityError> {
    let current = cg_rect(current);
    let destination = cg_rect(destination);
    let moves = destination.origin != current.origin;
    let resizes = destination.size != current.size;
    // Reject a failed capability check before changing either attribute.
    if (moves && !settable(POSITION)?) || (resizes && !settable(SIZE)?) {
        return Err(AccessibilityError::Native(AXError::AttributeUnsupported));
    }
    let position = moves
        .then(|| position_value(destination.origin))
        .transpose()?;
    let size = resizes.then(|| size_value(destination.size)).transpose()?;
    write_values(position.as_deref(), size.as_deref(), set)
}

fn position_value(position: CGPoint) -> Result<CFRetained<AXValue>, AccessibilityError> {
    if !position.x.is_finite() || !position.y.is_finite() {
        return Err(AccessibilityError::InvalidAccessibilityValue);
    }
    // AXValueCreate copies the CGPoint using its matching type.
    unsafe { AXValue::new(AXValueType::CGPoint, NonNull::from(&position).cast()) }
        .ok_or(AccessibilityError::InvalidAccessibilityValue)
}

fn size_value(size: CGSize) -> Result<CFRetained<AXValue>, AccessibilityError> {
    if !size.width.is_finite() || !size.height.is_finite() {
        return Err(AccessibilityError::InvalidAccessibilityValue);
    }
    // AXValueCreate copies the CGSize using its matching type.
    unsafe { AXValue::new(AXValueType::CGSize, NonNull::from(&size).cast()) }
        .ok_or(AccessibilityError::InvalidAccessibilityValue)
}

fn write_values(
    position: Option<&AXValue>,
    size: Option<&AXValue>,
    mut set: impl FnMut(&'static str, &AXValue) -> Result<(), AccessibilityError>,
) -> Result<(), AccessibilityError> {
    if let Some(position) = position {
        set(POSITION, position)?;
    }
    if let Some(size) = size {
        set(SIZE, size)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const FRAME: Rect = Rect {
        x: 11.0,
        y: 22.0,
        width: -10.0,
        height: -20.0,
    };

    #[derive(Debug, PartialEq)]
    enum CommandCall {
        ReadCloseButton,
        Press(u32),
        ReadFullScreen,
        SetBoolean(&'static str, bool),
    }

    struct CommandProbe {
        button: Option<u32>,
        press: AXError,
        full_screen: Result<Option<bool>, AccessibilityError>,
        write: Result<(), AccessibilityError>,
        calls: RefCell<Vec<CommandCall>>,
    }

    impl Default for CommandProbe {
        fn default() -> Self {
            Self {
                button: Some(17),
                press: AXError::Success,
                full_screen: Ok(Some(false)),
                write: Ok(()),
                calls: RefCell::default(),
            }
        }
    }

    impl CommandWindow for CommandProbe {
        type CloseButton = u32;

        fn close_button(&self) -> Result<Option<Self::CloseButton>, AccessibilityError> {
            self.calls.borrow_mut().push(CommandCall::ReadCloseButton);
            Ok(self.button)
        }

        fn press(&self, button: &Self::CloseButton) -> AXError {
            self.calls.borrow_mut().push(CommandCall::Press(*button));
            self.press
        }

        fn full_screen(&self) -> Result<Option<bool>, AccessibilityError> {
            self.calls.borrow_mut().push(CommandCall::ReadFullScreen);
            self.full_screen
        }

        fn set_boolean(
            &self,
            attribute: &'static str,
            value: bool,
        ) -> Result<(), AccessibilityError> {
            self.calls
                .borrow_mut()
                .push(CommandCall::SetBoolean(attribute, value));
            self.write
        }
    }

    #[test]
    fn close_only_presses_the_captured_button_and_preserves_ax_failure() {
        for (press, result) in [
            (AXError::Success, Ok(())),
            (
                AXError::ActionUnsupported,
                Err(AccessibilityError::UnsupportedOperation),
            ),
            (
                AXError::CannotComplete,
                Err(AccessibilityError::Native(AXError::CannotComplete)),
            ),
        ] {
            let window = CommandProbe {
                press,
                ..CommandProbe::default()
            };
            assert_eq!(
                perform_window_command(&window, FocusedWindowCommand::Close),
                result
            );
            assert_eq!(
                *window.calls.borrow(),
                [CommandCall::ReadCloseButton, CommandCall::Press(17)]
            );
        }
        let window = CommandProbe {
            button: None,
            ..CommandProbe::default()
        };
        assert_eq!(
            perform_window_command(&window, FocusedWindowCommand::Close),
            Err(AccessibilityError::UnsupportedOperation)
        );
        assert_eq!(*window.calls.borrow(), [CommandCall::ReadCloseButton]);
    }

    #[test]
    fn minimize_sets_only_the_minimized_flag() {
        let error = Err(AccessibilityError::Native(AXError::AttributeUnsupported));
        let window = CommandProbe {
            write: error,
            ..CommandProbe::default()
        };
        assert_eq!(
            perform_window_command(&window, FocusedWindowCommand::Minimize),
            error
        );
        assert_eq!(
            *window.calls.borrow(),
            [CommandCall::SetBoolean(MINIMIZED, true)]
        );
    }

    #[test]
    fn full_screen_toggles_once_and_never_writes_an_unavailable_or_invalid_state() {
        let write = Err(AccessibilityError::Native(AXError::CannotComplete));
        for state in [false, true] {
            let window = CommandProbe {
                full_screen: Ok(Some(state)),
                write,
                ..CommandProbe::default()
            };
            assert_eq!(
                perform_window_command(&window, FocusedWindowCommand::ToggleFullScreen),
                write
            );
            assert_eq!(
                *window.calls.borrow(),
                [
                    CommandCall::ReadFullScreen,
                    CommandCall::SetBoolean(FULL_SCREEN, !state)
                ]
            );
        }
        for (full_screen, error) in [
            (Ok(None), AccessibilityError::UnsupportedOperation),
            (
                Err(AccessibilityError::InvalidAccessibilityValue),
                AccessibilityError::InvalidAccessibilityValue,
            ),
        ] {
            let window = CommandProbe {
                full_screen,
                ..CommandProbe::default()
            };
            assert_eq!(
                perform_window_command(&window, FocusedWindowCommand::ToggleFullScreen),
                Err(error)
            );
            assert_eq!(*window.calls.borrow(), [CommandCall::ReadFullScreen]);
        }
    }

    #[test]
    fn read_only_size_blocks_both_writes() {
        assert_eq!(
            write_frame(FRAME, true, || Ok(false), |_, _| panic!("no write")),
            Err(AccessibilityError::Native(AXError::AttributeUnsupported))
        );
    }

    #[test]
    fn unavailable_preflight_allows_standardized_position_then_size_writes() {
        let mut attributes = vec![];
        let result = write_frame(
            FRAME,
            true,
            || Err(AccessibilityError::Native(AXError::CannotComplete)),
            |name, value| {
                attributes.push(name);
                if name == POSITION {
                    assert_eq!(point(value), Ok(CGPoint::new(1.0, 2.0)));
                    assert_eq!(
                        dimensions(value),
                        Err(AccessibilityError::InvalidAccessibilityValue)
                    );
                } else {
                    assert_eq!(dimensions(value), Ok(CGSize::new(10.0, 20.0)));
                }
                Ok(())
            },
        );
        assert_eq!(result, Ok(()));
        assert_eq!(attributes, [POSITION, SIZE]);
    }

    #[test]
    fn position_only_never_preflights_size_and_a_failed_position_stops_writes() {
        let error = AccessibilityError::Native(AXError::CannotComplete);
        let mut attributes = vec![];
        assert_eq!(
            write_frame(
                FRAME,
                false,
                || panic!("no size preflight"),
                |name, _| {
                    attributes.push(name);
                    Ok(())
                }
            ),
            Ok(())
        );
        assert_eq!(attributes, [POSITION]);
        attributes.clear();
        assert_eq!(
            write_frame(
                FRAME,
                true,
                || Ok(true),
                |name, _| {
                    attributes.push(name);
                    Err(error)
                }
            ),
            Err(error)
        );
        assert_eq!(attributes, [POSITION]);
    }

    #[test]
    fn captured_frame_requires_two_typed_values_and_positive_dimensions() {
        let position = position_value(CGPoint::new(10.0, 20.0)).unwrap();
        let size = size_value(CGSize::new(240.0, 180.0)).unwrap();
        let invalid_size = size_value(CGSize::new(0.0, 180.0)).unwrap();
        let values = CFArray::<CFType>::from_objects(&[&position, &size]);
        assert_eq!(
            read_frame_values(&values),
            Ok(Rect {
                x: 10.0,
                y: 20.0,
                width: 240.0,
                height: 180.0,
            })
        );
        for values in [
            CFArray::<CFType>::from_objects(&[&position]),
            CFArray::<CFType>::from_objects(&[&size, &position]),
            CFArray::<CFType>::from_objects(&[&position, &invalid_size]),
        ] {
            assert_eq!(
                read_frame_values(&values),
                Err(AccessibilityError::InvalidAccessibilityValue)
            );
        }
    }

    #[test]
    fn captured_frame_checks_both_capabilities_before_any_write() {
        let current = Rect {
            x: 0.0,
            y: 0.0,
            width: 240.0,
            height: 180.0,
        };
        let destination = Rect {
            x: 20.0,
            width: 120.0,
            ..current
        };
        for (response, expected) in [
            (Ok(false), AXError::AttributeUnsupported),
            (
                Err(AccessibilityError::Native(AXError::CannotComplete)),
                AXError::CannotComplete,
            ),
        ] {
            let mut checked = vec![];
            let result = write_changed_frame(
                current,
                destination,
                |name| {
                    checked.push(name);
                    if name == POSITION { Ok(true) } else { response }
                },
                |_, _| panic!("no write when a required attribute cannot be changed"),
            );
            assert_eq!(checked, [POSITION, SIZE]);
            assert_eq!(result, Err(AccessibilityError::Native(expected)));
        }
    }

    #[test]
    fn captured_frame_checks_and_writes_only_changed_attributes() {
        let current = Rect {
            x: 0.0,
            y: 0.0,
            width: 240.0,
            height: 180.0,
        };
        let moved = Rect { x: 20.0, ..current };
        let resized = Rect {
            width: 120.0,
            ..current
        };
        let moved_and_resized = Rect {
            x: moved.x,
            ..resized
        };
        for (destination, attributes) in [
            (current, &[][..]),
            (moved, &[POSITION]),
            (resized, &[SIZE]),
            (moved_and_resized, &[POSITION, SIZE]),
        ] {
            let mut checked = vec![];
            let mut written = vec![];
            let result = write_changed_frame(
                current,
                destination,
                |name| {
                    checked.push(name);
                    Ok(true)
                },
                |name, value| {
                    written.push(name);
                    if name == POSITION {
                        assert_eq!(point(value), Ok(cg_rect(destination).origin));
                    } else {
                        assert_eq!(dimensions(value), Ok(cg_rect(destination).size));
                    }
                    Ok(())
                },
            );
            assert_eq!(result, Ok(()));
            assert_eq!(checked, attributes);
            assert_eq!(written, attributes);
        }
    }
}
