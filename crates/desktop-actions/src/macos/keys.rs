mod layout;

pub use layout::key_display_text;

pub(super) mod native {
    use super::layout::KeyboardLayout;
    use crate::ModifierFlags;
    use objc2::{MainThreadMarker, rc::Retained, rc::autoreleasepool};
    use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
    use objc2_core_graphics::{
        CGEvent, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    };
    use std::sync::Mutex;

    static POSTING: Mutex<()> = Mutex::new(());
    const MODIFIER_FLAGS: CGEventFlags = CGEventFlags::MaskAlphaShift
        .union(CGEventFlags::MaskShift)
        .union(CGEventFlags::MaskControl)
        .union(CGEventFlags::MaskAlternate)
        .union(CGEventFlags::MaskCommand)
        .union(CGEventFlags::MaskHelp)
        .union(CGEventFlags::MaskSecondaryFn);
    /// Quartz sets these for arrow and function keys, and shortcuts of the system need them.
    const KEY_FLAGS: CGEventFlags =
        CGEventFlags::MaskNumericPad.union(CGEventFlags::MaskSecondaryFn);

    #[derive(Debug, PartialEq, Eq)]
    pub(crate) enum EditingPost {
        Posted,
        LayoutUnavailable,
        Failed,
    }

    fn hid_modifier_flags() -> CGEventFlags {
        CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState) & MODIFIER_FLAGS
    }

    fn keyboard_flags(modifiers: ModifierFlags) -> CGEventFlags {
        let mut flags = CGEventFlags::empty();
        for (bit, flag) in [
            (ModifierFlags::META, CGEventFlags::MaskCommand),
            (ModifierFlags::SHIFT, CGEventFlags::MaskShift),
            (ModifierFlags::ALT, CGEventFlags::MaskAlternate),
            (ModifierFlags::CONTROL, CGEventFlags::MaskControl),
            (ModifierFlags::FUNCTION, CGEventFlags::MaskSecondaryFn),
        ] {
            if modifiers.contains(bit) {
                flags.insert(flag);
            }
        }
        flags
    }

    pub(crate) fn post_keyboard(
        virtual_key: u16,
        modifiers: ModifierFlags,
        mut check: impl FnMut() -> bool,
    ) -> bool {
        if !check() {
            return false;
        }
        keyboard_pair(
            virtual_key,
            keyboard_flags(modifiers),
            hid_modifier_flags,
            |_| check(),
            post_to_hid,
        )
    }

    pub(crate) fn post_editing_shortcut(
        main: MainThreadMarker,
        letter: u8,
        shift: bool,
        mut check: impl FnMut() -> bool,
    ) -> EditingPost {
        if !check() {
            return EditingPost::Failed;
        }
        let Some(layout) = KeyboardLayout::capture(main) else {
            return EditingPost::LayoutUnavailable;
        };
        let Some(key) = layout.resolve(letter, shift) else {
            return EditingPost::LayoutUnavailable;
        };
        editing_pair(
            key,
            shift,
            check,
            || layout.is_current(main, key, letter, shift),
            post_to_hid,
        )
    }

    fn editing_pair(
        key: u16,
        shift: bool,
        mut check: impl FnMut() -> bool,
        is_current: impl Fn() -> bool,
        post: impl FnMut(&CGEvent),
    ) -> EditingPost {
        let modifiers = ModifierFlags::META
            | if shift {
                ModifierFlags::SHIFT
            } else {
                ModifierFlags::NONE
            };
        let mut stale = false;
        let sent = keyboard_pair(
            key,
            keyboard_flags(modifiers),
            hid_modifier_flags,
            |verify_layout| {
                if !check() {
                    return false;
                }
                if verify_layout {
                    stale = !is_current();
                }
                !stale
            },
            post,
        );
        match (stale, sent) {
            (true, _) => EditingPost::LayoutUnavailable,
            (false, true) => EditingPost::Posted,
            (false, false) => EditingPost::Failed,
        }
    }

    pub(crate) fn post_system(code: u16, mut check: impl FnMut() -> bool) -> bool {
        if !check() {
            return false;
        }
        autoreleasepool(|_| {
            post_pair(
                |down| system_event(code, down),
                |_| {},
                |_| check(),
                |event| post_to_hid(event),
            )
        })
    }

    fn keyboard_pair(
        virtual_key: u16,
        flags: CGEventFlags,
        current_flags: impl FnOnce() -> CGEventFlags,
        check: impl FnMut(bool) -> bool,
        mut post: impl FnMut(&CGEvent),
    ) -> bool {
        post_pair(
            |down| {
                let event = CGEvent::new_keyboard_event(None, virtual_key, down)?;
                let key_flags = CGEvent::flags(Some(&event)) & KEY_FLAGS;
                let modifiers = if down { flags } else { CGEventFlags::empty() };
                CGEvent::set_flags(Some(&event), key_flags | modifiers);
                Some(event)
            },
            |up| {
                let key_flags = CGEvent::flags(Some(up));
                CGEvent::set_flags(Some(up), key_flags | current_flags());
            },
            check,
            |event| post(event),
        )
    }

    fn system_event(code: u16, down: bool) -> Option<Retained<CGEvent>> {
        // NX_SUBTYPE_AUX_CONTROL_BUTTONS with NX_KEYDOWN / NX_KEYUP state.
        let state = (if down { 10 } else { 11 }) << 8;
        NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
            NSEventType::SystemDefined,
            Default::default(),
            NSEventModifierFlags(state),
            0.0,
            0,
            None,
            8,
            ((usize::from(code) << 16) | state) as isize,
            -1,
        )?
        .CGEvent()
    }

    fn post_to_hid(event: &CGEvent) {
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(event));
    }

    fn post_pair<Event>(
        mut make_event: impl FnMut(bool) -> Option<Event>,
        prepare_release: impl FnOnce(&Event),
        mut check: impl FnMut(bool) -> bool,
        mut post: impl FnMut(&Event),
    ) -> bool {
        let Some(down) = make_event(true) else {
            return false;
        };
        let Some(up) = make_event(false) else {
            return false;
        };
        let Ok(_pair) = POSTING.lock() else {
            return false;
        };
        if !check(true) {
            return false;
        }
        // Quartz may reflect our synthetic flags after the down event. Sample
        // the prior flags under the lock and then give cancellation a last check.
        prepare_release(&up);
        if !check(false) {
            return false;
        }
        post(&down);
        post(&up);
        true
    }

    #[cfg(test)]
    mod tests;
}
