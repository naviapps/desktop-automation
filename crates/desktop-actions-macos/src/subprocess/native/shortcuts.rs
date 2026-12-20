use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{NSFileManager, NSString, NSUTF8StringEncoding};
use std::{cmp::Ordering, collections::HashSet};

#[cfg(test)]
mod tests;

pub(super) fn is_executable(executable: &str) -> bool {
    autoreleasepool(|_| {
        NSFileManager::defaultManager().isExecutableFileAtPath(&NSString::from_str(executable))
    })
}

pub(super) fn names(bytes: &[u8]) -> Option<Vec<String>> {
    let output = std::str::from_utf8(bytes).ok()?;
    let output = output.strip_prefix('\u{feff}').unwrap_or(output);
    let mut seen = HashSet::new();

    autoreleasepool(|_| {
        let mut names: Vec<_> = output
            .split([
                '\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
            ])
            .filter(|name| !name.is_empty() && seen.insert(*name))
            .map(|name| (name, NSString::from_str(name)))
            .collect();
        names.sort_by(compare);
        Some(
            names
                .into_iter()
                .map(|(original, _)| original.to_owned())
                .collect(),
        )
    })
}

fn compare(
    (left, native_left): &(&str, Retained<NSString>),
    (right, native_right): &(&str, Retained<NSString>),
) -> Ordering {
    Ordering::from(native_left.localizedCaseInsensitiveCompare(native_right))
        // Swift's locale-independent String order compares NFC on a localized tie.
        .then_with(|| canonical_utf8(native_left).cmp(&canonical_utf8(native_right)))
        .then_with(|| left.cmp(right))
}

fn canonical_utf8(value: &NSString) -> Vec<u8> {
    value
        .precomposedStringWithCanonicalMapping()
        .dataUsingEncoding(NSUTF8StringEncoding)
        .expect("UTF-8 names remain encodable after canonical composition")
        .to_vec()
}
