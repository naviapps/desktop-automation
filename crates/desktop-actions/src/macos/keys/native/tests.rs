use super::*;
use objc2_core_graphics::{CGEventField, CGEventType};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

#[test]
fn portable_modifiers_map_to_native_key_down_flags() {
    for (modifier, flag) in [
        (ModifierFlags::META, CGEventFlags::MaskCommand),
        (ModifierFlags::SHIFT, CGEventFlags::MaskShift),
        (ModifierFlags::ALT, CGEventFlags::MaskAlternate),
        (ModifierFlags::CONTROL, CGEventFlags::MaskControl),
        (ModifierFlags::FUNCTION, CGEventFlags::MaskSecondaryFn),
    ] {
        assert_eq!(keyboard_flags(modifier), flag);
    }
    assert_eq!(keyboard_flags(ModifierFlags::NONE), CGEventFlags::empty());
}

#[test]
fn arrow_and_function_keys_keep_the_flags_of_a_real_keyboard() {
    let arrow = CGEventFlags::MaskNumericPad | CGEventFlags::MaskSecondaryFn;
    for (key, expected) in [
        (124, arrow),
        (103, CGEventFlags::MaskSecondaryFn),
        (12, CGEventFlags::empty()),
    ] {
        let mut flags = Vec::new();
        assert!(keyboard_pair(
            key,
            CGEventFlags::MaskControl,
            || CGEventFlags::MaskShift,
            |_| true,
            |event| flags.push(CGEvent::flags(Some(event))),
        ));
        assert_eq!(
            flags,
            [
                expected | CGEventFlags::MaskControl,
                expected | CGEventFlags::MaskShift
            ]
        );
    }
}

#[test]
fn keyboard_up_restores_live_modifiers_from_before_down() {
    let held = CGEventFlags::MaskShift | CGEventFlags::MaskAlphaShift;
    let shortcut = CGEventFlags::MaskCommand | CGEventFlags::MaskAlternate;
    let current_flags = Cell::new(held);
    let mut events = Vec::new();
    for (key, flags) in [(12, shortcut), (13, CGEventFlags::empty())] {
        assert!(keyboard_pair(
            key,
            flags,
            || current_flags.get(),
            |_| true,
            |event| {
                let flags = CGEvent::flags(Some(event));
                events.push((CGEvent::r#type(Some(event)), flags));
                assert_eq!(
                    CGEvent::integer_value_field(Some(event), CGEventField::KeyboardEventKeycode),
                    i64::from(key)
                );
                assert_eq!(
                    CGEvent::integer_value_field(
                        Some(event),
                        CGEventField::KeyboardEventAutorepeat
                    ),
                    0
                );
                // Simulate Quartz reflecting the most recently posted flags.
                current_flags.set(flags);
            },
        ));
    }
    assert_eq!(
        events,
        [
            (CGEventType::KeyDown, shortcut),
            (CGEventType::KeyUp, held),
            (CGEventType::KeyDown, CGEventFlags::empty()),
            (CGEventType::KeyUp, held),
        ]
    );
    assert_eq!(current_flags.get(), held);
}

#[test]
fn system_key_edges_keep_the_consumer_event_payload() {
    autoreleasepool(|_| {
        for (down, state) in [(true, 0x0a00), (false, 0x0b00)] {
            let core_event = system_event(16, down).unwrap();
            let event = NSEvent::eventWithCGEvent(&core_event).unwrap();
            assert_eq!(event.r#type(), NSEventType::SystemDefined);
            assert_eq!(event.subtype().0, 8);
            assert_eq!(event.data1(), (16 << 16) | state);
            assert_eq!(event.data2(), -1);
        }
    });
}

#[test]
fn allocation_or_guard_failure_posts_neither_edge() {
    for (unavailable, allowed, expected) in [
        (Some(true), None, &["down"][..]),
        (Some(false), None, &["down", "up"]),
        (None, Some(true), &["down", "up", "layout"]),
        (
            None,
            Some(false),
            &["down", "up", "layout", "modifiers", "cancellation"],
        ),
        (
            None,
            None,
            &[
                "down",
                "up",
                "layout",
                "modifiers",
                "cancellation",
                "post",
                "post",
            ],
        ),
    ] {
        let trace = RefCell::new(Vec::new());
        let posted = post_pair(
            |down| {
                trace.borrow_mut().push(if down { "down" } else { "up" });
                (unavailable != Some(down)).then_some(down)
            },
            |_| trace.borrow_mut().push("modifiers"),
            |layout| {
                trace
                    .borrow_mut()
                    .push(if layout { "layout" } else { "cancellation" });
                allowed != Some(layout)
            },
            |_| trace.borrow_mut().push("post"),
        );
        assert_eq!(posted, unavailable.is_none() && allowed.is_none());
        assert_eq!(*trace.borrow(), expected);
    }
}

#[test]
fn editing_pair_distinguishes_stale_layout_from_cancellation() {
    for (current, cancelled, expected) in [
        (false, false, EditingPost::LayoutUnavailable),
        (true, true, EditingPost::Failed),
        (true, false, EditingPost::Posted),
    ] {
        let trace = RefCell::new(Vec::new());
        let checks = Cell::new(0);
        let result = editing_pair(
            14,
            true,
            || {
                trace.borrow_mut().push("check");
                checks.set(checks.get() + 1);
                !cancelled || checks.get() == 1
            },
            || {
                trace.borrow_mut().push("layout");
                current
            },
            |event| {
                assert_eq!(
                    CGEvent::integer_value_field(Some(event), CGEventField::KeyboardEventKeycode),
                    14
                );
                match CGEvent::r#type(Some(event)) {
                    CGEventType::KeyDown => {
                        assert_eq!(
                            CGEvent::flags(Some(event)),
                            CGEventFlags::MaskCommand | CGEventFlags::MaskShift
                        );
                        trace.borrow_mut().push("down");
                    }
                    CGEventType::KeyUp => trace.borrow_mut().push("up"),
                    _ => panic!("Unexpected keyboard event"),
                }
            },
        );
        assert_eq!(result, expected);
        match expected {
            EditingPost::LayoutUnavailable => assert_eq!(*trace.borrow(), ["check", "layout"]),
            EditingPost::Failed => assert_eq!(*trace.borrow(), ["check", "layout", "check"]),
            EditingPost::Posted => {
                assert_eq!(*trace.borrow(), ["check", "layout", "check", "down", "up"])
            }
        }
    }
}

#[test]
fn concurrent_pairs_are_serialized_and_cancelled_waiters_do_not_post() {
    for cancel in [false, true] {
        let events = Mutex::new(Vec::new());
        let cancelled = AtomicBool::new(false);
        let (down, down_observed) = channel();
        let (release, release_requested) = channel();
        let (prepared, prepared_observed) = channel();
        let (posted, post_observed) = channel();
        let deadline = Duration::from_secs(5);

        thread::scope(|scope| {
            let events = &events;
            let first = scope.spawn(move || {
                post_pair(
                    Some,
                    |_| {},
                    |_| true,
                    |&pressed| {
                        events.lock().unwrap().push(("keyboard", pressed));
                        if pressed {
                            down.send(()).unwrap();
                            release_requested.recv_timeout(deadline).unwrap();
                        }
                    },
                )
            });
            down_observed.recv_timeout(deadline).unwrap();
            let waiting = &cancelled;
            let second = scope.spawn(move || {
                post_pair(
                    |pressed| {
                        if !pressed {
                            prepared.send(()).unwrap();
                        }
                        Some(pressed)
                    },
                    |_| {},
                    |_| !waiting.load(Ordering::Relaxed),
                    |&pressed| {
                        events.lock().unwrap().push(("system", pressed));
                        posted.send(()).unwrap();
                    },
                )
            });
            prepared_observed.recv_timeout(deadline).unwrap();
            let premature_post = post_observed.recv_timeout(Duration::from_millis(100));
            cancelled.store(cancel, Ordering::Relaxed);
            release.send(()).unwrap();
            assert!(first.join().unwrap());
            assert_eq!(second.join().unwrap(), !cancel);
            assert_eq!(
                premature_post,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            );
        });

        let mut expected = vec![("keyboard", true), ("keyboard", false)];
        if !cancel {
            expected.extend([("system", true), ("system", false)]);
        }
        assert_eq!(events.into_inner().unwrap(), expected);
    }
}

#[test]
fn cancellation_after_down_still_posts_up() {
    let cancelled = Cell::new(false);
    let mut events = Vec::new();
    assert!(post_pair(
        Some,
        |_| {},
        |_| !cancelled.get(),
        |&pressed| {
            events.push(pressed);
            cancelled.set(true);
        },
    ));
    assert_eq!(events, [true, false]);
}
