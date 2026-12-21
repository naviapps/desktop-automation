use std::{
    cmp::Ordering,
    collections::{HashMap, hash_map::Entry},
};

use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{NSCharacterSet, NSString};

use crate::RegularApplicationLabel;

struct PickerLabel {
    label: RegularApplicationLabel,
    identifier: Retained<NSString>,
    name: Retained<NSString>,
    blank_name: bool,
}

impl PickerLabel {
    fn prefers_name_to(&self, other: &Self) -> bool {
        if self.blank_name != other.blank_name {
            return !self.blank_name;
        }
        Ordering::from(self.name.localizedStandardCompare(&other.name))
            .then_with(|| self.label.display_name.cmp(&other.label.display_name))
            .is_lt()
    }
}

/// Prepares running application labels for a picker with one row per bundle.
///
/// Groups canonically equivalent bundle identifiers with case preserved. Keeps
/// the original spelling of the selected row and prefers nonblank names. Selects
/// among names by localized standard order, then literal name order, retaining
/// the first row when its name ties. Sorts the resulting rows by localized
/// standard name and identifier, using literal identifiers to break ties.
pub fn ordered_unique_regular_application_labels(
    labels: Vec<RegularApplicationLabel>,
) -> Vec<RegularApplicationLabel> {
    autoreleasepool(|_| {
        let whitespace = NSCharacterSet::whitespaceAndNewlineCharacterSet();
        let mut bundles: HashMap<String, PickerLabel> = HashMap::new();
        for label in labels {
            let identifier = NSString::from_str(&label.bundle_identifier);
            let name = NSString::from_str(&label.display_name);
            let key = identifier
                .precomposedStringWithCanonicalMapping()
                .to_string();
            let candidate = PickerLabel {
                blank_name: name.stringByTrimmingCharactersInSet(&whitespace).is_empty(),
                identifier,
                name,
                label,
            };
            match bundles.entry(key) {
                Entry::Vacant(slot) => {
                    slot.insert(candidate);
                }
                Entry::Occupied(mut slot) if candidate.prefers_name_to(slot.get()) => {
                    slot.insert(candidate);
                }
                _ => (),
            }
        }
        let mut bundles = bundles.into_values().collect::<Vec<_>>();
        bundles.sort_unstable_by(|left, right| {
            Ordering::from(left.name.localizedStandardCompare(&right.name))
                .then_with(|| {
                    left.identifier
                        .localizedStandardCompare(&right.identifier)
                        .into()
                })
                .then_with(|| {
                    left.label
                        .bundle_identifier
                        .cmp(&right.label.bundle_identifier)
                })
        });
        bundles.into_iter().map(|row| row.label).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picker_rows(rows: &[(&str, &str)]) -> Vec<(String, String)> {
        ordered_unique_regular_application_labels(
            rows.iter()
                .map(|(identifier, name)| RegularApplicationLabel {
                    bundle_identifier: (*identifier).into(),
                    display_name: (*name).into(),
                })
                .collect(),
        )
        .into_iter()
        .map(|row| (row.bundle_identifier, row.display_name))
        .collect()
    }

    #[test]
    fn picker_orders_by_localized_name_then_bundle_identifier() {
        let rows = [
            ("com.example.app10", "App 10"),
            ("com.example.app2", "app 2"),
            ("com.example.beta", "App 1"),
            ("com.example.alpha", "App 1"),
        ];
        assert_eq!(
            picker_rows(&rows),
            [rows[3], rows[2], rows[1], rows[0]].map(|(id, name)| (id.to_owned(), name.to_owned()))
        );
    }

    #[test]
    fn picker_chooses_one_usable_label_per_canonical_bundle() {
        let mut rows = [
            ("com.example.café", " \n"),
            ("com.example.cafe\u{301}", "Zulu"),
            ("com.example.café", "Alpha"),
        ];
        let expected = [("com.example.café".to_owned(), "Alpha".to_owned())];
        assert_eq!(picker_rows(&rows), expected);
        rows.reverse();
        assert_eq!(picker_rows(&rows), expected);
    }

    #[test]
    fn picker_keeps_case_distinct_and_retains_the_first_spelling_when_names_tie() {
        let mut aliases = [
            ("com.example.cafe\u{301}", "Editor"),
            ("com.example.café", "Editor"),
            ("com.example.Café", "Beta"),
        ];
        let expected = |(identifier, name): (&str, &str)| (identifier.to_owned(), name.to_owned());
        assert_eq!(
            picker_rows(&aliases),
            [expected(aliases[2]), expected(aliases[0])]
        );
        aliases.swap(0, 1);
        assert_eq!(
            picker_rows(&aliases),
            [expected(aliases[2]), expected(aliases[0])]
        );
    }
}
