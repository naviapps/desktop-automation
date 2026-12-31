use serde::Serialize;
use std::borrow::Borrow;
use std::collections::BTreeSet;

crate::serde_object::object_serde! {
    "WindowFilter";
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    /// Reusable snapshot selection. Identifiers belong to their native platform;
    /// application identifiers are opaque host/adapter strings, not paths to execute.
    #[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
    pub struct WindowFilter {
        /// Applications to include. Empty includes all.
        #[serde(default)]
        pub included_owner_application_identifiers: BTreeSet<String>,
        /// Processes to include. Empty includes all.
        #[serde(default)]
        pub included_owner_process_identifiers: BTreeSet<i64>,
        /// Windows to include. Empty includes all.
        #[serde(default)]
        pub included_window_identifiers: BTreeSet<u64>,
        /// Applications to exclude.
        #[serde(default)]
        pub excluded_owner_application_identifiers: BTreeSet<String>,
        /// Processes to exclude.
        #[serde(default)]
        pub excluded_owner_process_identifiers: BTreeSet<i64>,
        /// Windows to exclude.
        #[serde(default)]
        pub excluded_window_identifiers: BTreeSet<u64>,
    }
}

/// Candidate selection before resolving optional application metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterMatch {
    /// A numeric identity condition rejected the candidate.
    Excluded,
    /// The candidate passed every condition without an application identifier.
    Included,
    /// The numeric identity passed and application conditions still need evaluation.
    RequiresApplicationIdentifier,
}

impl WindowFilter {
    /// Whether supplying an application identifier can affect a numeric match.
    pub fn has_application_conditions(&self) -> bool {
        !self.included_owner_application_identifiers.is_empty()
            || !self.excluded_owner_application_identifiers.is_empty()
    }

    /// Evaluate the numeric identity and determine whether application metadata can affect selection.
    pub fn match_identity(&self, window: u64, process: i64) -> FilterMatch {
        if !self.matches_numeric_identity(window, process) {
            FilterMatch::Excluded
        } else if self.has_application_conditions() {
            FilterMatch::RequiresApplicationIdentifier
        } else {
            FilterMatch::Included
        }
    }

    /// Admit a candidate whose application identifier is still unknown.
    pub fn includes_native_candidate(
        &self,
        window: u64,
        process: i64,
        defer_application: bool,
    ) -> bool {
        self.matches_numeric_identity(window, process)
            && (defer_application || self.matches_application_identifier(None))
    }

    /// All nonempty include sets must match. Any exclusion wins, including when
    /// the same identifier is also included. A missing application ID never
    /// satisfies an application include set.
    pub fn includes(&self, window: u64, process: i64, application: Option<&str>) -> bool {
        self.matches_numeric_identity(window, process)
            && self.matches_application_identifier(application)
    }

    /// Apply the remaining application conditions after admitting a numeric identity.
    pub fn matches_application_identifier(&self, application: Option<&str>) -> bool {
        matches_filter(
            application,
            &self.included_owner_application_identifiers,
            &self.excluded_owner_application_identifiers,
        )
    }

    fn matches_numeric_identity(&self, window: u64, process: i64) -> bool {
        matches_filter(
            Some(&window),
            &self.included_window_identifiers,
            &self.excluded_window_identifiers,
        ) && matches_filter(
            Some(&process),
            &self.included_owner_process_identifiers,
            &self.excluded_owner_process_identifiers,
        )
    }
}

fn matches_filter<T: Borrow<Q> + Ord, Q: Ord + ?Sized>(
    value: Option<&Q>,
    included: &BTreeSet<T>,
    excluded: &BTreeSet<T>,
) -> bool {
    match value {
        Some(value) => {
            (included.is_empty() || included.contains(value)) && !excluded.contains(value)
        }
        None => included.is_empty(),
    }
}
