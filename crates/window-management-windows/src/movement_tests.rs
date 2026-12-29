use super::*;
use window_management::CycleDirection;

#[test]
fn owned_child_window_rejects_virtual_desktop_frame_and_state_effects() {
    struct OwnedWindow(HWND);
    impl Drop for OwnedWindow {
        fn drop(&mut self) {
            unsafe { DestroyWindow(self.0) };
        }
    }
    let class: Vec<u16> = "STATIC".encode_utf16().chain(Some(0)).collect();
    let create = |parent, style| {
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                null(),
                style,
                20,
                30,
                100,
                80,
                parent,
                null_mut(),
                null_mut(),
                null(),
            )
        };
        assert!(
            !hwnd.is_null(),
            "owned hidden test window could not be created"
        );
        OwnedWindow(hwnd)
    };
    let parent = create(null_mut(), WS_OVERLAPPED);
    let child = create(parent.0, WS_CHILD);
    let child_identity = identity(child.0).unwrap();
    let original = window(child_identity).unwrap().frame;
    let requested = Rect {
        x: 200.0,
        ..original
    };
    assert_eq!(
        set_frame(child_identity, requested).unwrap_err(),
        Error::InvalidInput
    );
    assert_eq!(
        set_state(child_identity, WindowState::Minimized).unwrap_err(),
        Error::InvalidInput
    );
    assert_eq!(request_close(child_identity), Err(Error::InvalidInput));
    assert_eq!(window(child_identity).unwrap().frame, original);
}

#[test]
fn redundant_move_revalidates_the_capture_without_writing() {
    let identity = WindowIdentity {
        handle: 12,
        process: 34,
        thread: 56,
    };
    let frame = Rect {
        width: 10.0,
        height: 20.0,
        ..Rect::default()
    };
    let display = Display {
        frame,
        visible_frame: frame,
        identifier: Some(1),
        is_main: true,
    };
    let plan = window_management::movement_plan(
        MoveRequest {
            direction: CycleDirection::Next,
            preserves_relative_position: true,
        },
        frame,
        &[display],
        false,
    )
    .unwrap();
    let snapshot = WindowSnapshot {
        identity,
        frame,
        title: "Captured title".into(),
        minimized: false,
        maximized: false,
    };
    for result in [Ok(()), Err(Error::TargetChanged)] {
        let actual = apply_movement(
            identity,
            frame,
            plan,
            |observed, captured_frame| {
                assert_eq!(observed, identity);
                assert_eq!(captured_frame, frame);
                result.map(|()| snapshot.clone())
            },
            |_, _, _| panic!("Redundant move tried to set the frame"),
            || Ok(()),
        );
        match result {
            Ok(()) => {
                let retained = actual.unwrap();
                assert_eq!(retained.identity, identity);
                assert_eq!(retained.frame, frame);
                assert_eq!(retained.title, snapshot.title);
            }
            Err(expected) => assert_eq!(actual.unwrap_err(), expected),
        }
    }
}
