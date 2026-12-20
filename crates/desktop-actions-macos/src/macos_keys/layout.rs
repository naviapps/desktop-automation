use objc2::MainThreadMarker;
use objc2_core_foundation::{
    CFComparisonResult, CFData, CFRetained, CFString, CFStringCompareFlags, CFType,
};
use std::ffi::c_void;
use std::ptr::NonNull;

// UCKeyboardLayout in the macOS SDK's UnicodeUtilities.h is packed to 2 bytes.
const LAYOUT_HEADER_SIZE: usize = 40;
const LAYOUT_ALIGNMENT: usize = 2;
const MAX_LAYOUT_SIZE: usize = 1_048_576;
const KEY_ACTION_DOWN: u16 = 0;
// UCKeyTranslate uses the high byte of the Carbon modifier flags.
const COMMAND: u32 = 1;
const SHIFT: u32 = 2;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn TISCopyCurrentKeyboardInputSource() -> *mut CFType;
    fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut CFType;
    fn TISGetInputSourceProperty(input_source: &CFType, property: &CFString) -> *const CFType;
    fn LMGetKbdType() -> u8;
    static kTISPropertyInputSourceID: &'static CFString;
    static kTISPropertyUnicodeKeyLayoutData: &'static CFString;
}

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn UCKeyTranslate(
        layout: *const c_void,
        virtual_key: u16,
        key_action: u16,
        modifiers: u32,
        keyboard_type: u32,
        options: u32,
        dead_key_state: *mut u32,
        max_string_length: usize,
        actual_string_length: *mut usize,
        string: *mut u16,
    ) -> i32;
}

pub(super) struct KeyboardLayout {
    selected_source: CFRetained<CFString>,
    effective_source: CFRetained<CFString>,
    keyboard_type: u32,
    data: Vec<u8>,
}

impl KeyboardLayout {
    pub(super) fn capture(_main: MainThreadMarker) -> Option<Self> {
        let keyboard_type = u32::from(unsafe { LMGetKbdType() });
        let selected = copy_source(TISCopyCurrentKeyboardInputSource)?;
        let selected_source = source_identifier(&selected)?;
        let layout_source = copy_source(TISCopyCurrentKeyboardLayoutInputSource)?;
        let effective_source = source_identifier(&layout_source)?;
        let data = source_property(&layout_source, unsafe { kTISPropertyUnicodeKeyLayoutData })?
            .downcast_ref::<CFData>()?;
        if !(LAYOUT_HEADER_SIZE..=MAX_LAYOUT_SIZE).contains(&data.len())
            || data.byte_ptr().is_null()
        {
            return None;
        }
        let data = data.to_vec();
        let current = copy_source(TISCopyCurrentKeyboardInputSource)?;
        let current_source = source_identifier(&current)?;
        let current_layout = copy_source(TISCopyCurrentKeyboardLayoutInputSource)?;
        let current_layout = source_identifier(&current_layout)?;
        if !same_identifier(&selected_source, &current_source)
            || !same_identifier(&effective_source, &current_layout)
            || u32::from(unsafe { LMGetKbdType() }) != keyboard_type
        {
            return None;
        }
        Some(Self {
            selected_source,
            effective_source,
            keyboard_type,
            data,
        })
    }

    pub(super) fn resolve(&self, letter: u8, shift: bool) -> Option<u16> {
        unique_virtual_key(letter, |key| self.translate(key, shift))
    }

    pub(super) fn is_current(
        &self,
        main: MainThreadMarker,
        virtual_key: u16,
        letter: u8,
        shift: bool,
    ) -> bool {
        Self::capture(main).is_some_and(|current| {
            self.same_layout(&current)
                && matches_letter(letter, current.translate(virtual_key, shift))
        })
    }

    fn same_layout(&self, other: &Self) -> bool {
        self.keyboard_type == other.keyboard_type
            && same_identifier(&self.selected_source, &other.selected_source)
            && same_identifier(&self.effective_source, &other.effective_source)
            && self.data == other.data
    }

    fn translate(&self, virtual_key: u16, shift: bool) -> Option<u16> {
        let base = self.data.as_ptr();
        if base.align_offset(LAYOUT_ALIGNMENT) != 0 {
            return None;
        }
        let modifiers = COMMAND | if shift { SHIFT } else { 0 };
        let mut dead_state = 0;
        let mut count = 0;
        let mut character = 0;
        // The data was copied from TIS; the only output buffer holds one UTF-16 unit.
        // Dead-key state is local so checking it cannot affect text input.
        let status = unsafe {
            UCKeyTranslate(
                base.cast(),
                virtual_key,
                KEY_ACTION_DOWN,
                modifiers,
                self.keyboard_type,
                0,
                &mut dead_state,
                1,
                &mut count,
                &mut character,
            )
        };
        (status == 0 && dead_state == 0 && count == 1).then_some(character)
    }
}

fn copy_source(copy: unsafe extern "C" fn() -> *mut CFType) -> Option<CFRetained<CFType>> {
    // Both TISCopy functions return a retained CFType when successful.
    let pointer = NonNull::new(unsafe { copy() })?;
    Some(unsafe { CFRetained::from_raw(pointer) })
}

fn source_property<'source>(source: &'source CFType, key: &CFString) -> Option<&'source CFType> {
    // These two TIS properties are borrowed and valid while the source lives.
    unsafe { TISGetInputSourceProperty(source, key).as_ref() }
}

fn source_identifier(source: &CFType) -> Option<CFRetained<CFString>> {
    let identifier = source_property(source, unsafe { kTISPropertyInputSourceID })?
        .downcast_ref::<CFString>()?;
    if identifier.length() == 0 {
        return None;
    }
    CFString::new_copy(None, Some(identifier))
}

fn same_identifier(first: &CFString, second: &CFString) -> bool {
    first.compare(Some(second), CFStringCompareFlags::CompareNonliteral)
        == CFComparisonResult::CompareEqualTo
}

fn matches_letter(letter: u8, character: Option<u16>) -> bool {
    character.is_some_and(|value| {
        value == u16::from(letter) || value == u16::from(letter.to_ascii_uppercase())
    })
}

fn unique_virtual_key(letter: u8, mut translate: impl FnMut(u16) -> Option<u16>) -> Option<u16> {
    let mut matching = (0..=127).filter(|key| matches_letter(letter, translate(*key)));
    let key = matching.next()?;
    matching.next().is_none().then_some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_one_key_case_insensitively_and_rejects_an_ambiguous_layout() {
        assert_eq!(unique_virtual_key(b'a', |_| None), None);
        assert_eq!(
            unique_virtual_key(b'a', |key| (key == 127).then_some(65)),
            Some(127)
        );
        assert_eq!(
            unique_virtual_key(b'a', |key| match key {
                0 => Some(97),
                127 => Some(65),
                _ => None,
            }),
            None
        );
    }

    #[test]
    fn identity_includes_both_sources_keyboard_type_and_layout_bytes() {
        let layout = || KeyboardLayout {
            selected_source: CFString::from_str("selected"),
            effective_source: CFString::from_str("effective"),
            keyboard_type: 1,
            data: vec![0; LAYOUT_HEADER_SIZE],
        };
        let original = layout();
        assert!(original.same_layout(&layout()));
        assert!(!original.same_layout(&KeyboardLayout {
            selected_source: CFString::from_str("other"),
            ..layout()
        }));
        assert!(!original.same_layout(&KeyboardLayout {
            effective_source: CFString::from_str("other"),
            ..layout()
        }));
        assert!(!original.same_layout(&KeyboardLayout {
            keyboard_type: 2,
            ..layout()
        }));
        assert!(!original.same_layout(&KeyboardLayout {
            data: vec![1; LAYOUT_HEADER_SIZE],
            ..layout()
        }));
    }
}
