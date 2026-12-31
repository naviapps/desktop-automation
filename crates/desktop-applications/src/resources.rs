//! Bounded resources with generation-based load admission.
use std::fmt;

use crate::{ApplicationIdentifier, IdentifierKind};

/// How many resources a cache keeps.
pub const RESOURCE_CACHE_CAPACITY: usize = 128;

/// Borrowed installation/revision/variant tokens from the source platform.
#[derive(Debug, Clone, Copy)]
pub struct ResourceIdentity<'a> {
    /// The application.
    pub identifier: (IdentifierKind, &'a str),
    /// Where the application is installed.
    pub location: &'a str,
    /// A token that changes when the installation changes.
    pub revision: &'a str,
    /// A token for the kind of resource, such as an icon size or language.
    pub variant: &'a str,
}

struct Entry<T> {
    identifier: ApplicationIdentifier,
    location: String,
    revision: String,
    variant: String,
    generation: u64,
    value: Option<T>,
}

/// An independently owned cache of adapter-provided values.
pub struct ResourceCache<T> {
    generation: u64,
    entries: Vec<Entry<T>>,
}

impl<T> Default for ResourceCache<T> {
    fn default() -> Self {
        Self {
            generation: 0,
            entries: Vec::new(),
        }
    }
}

/// Resolving a resource can retire at most one cached value. Release that
/// value after leaving any synchronization or borrow guard around the cache.
#[must_use]
#[derive(Debug, PartialEq, Eq)]
pub struct ResourceResolution<T> {
    /// The key for loading or reading the value.
    pub generation: u64,
    /// The value that was removed to make room.
    pub retired: Option<T>,
}

/// Why a cache request failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceCacheError {
    /// The application identifier is invalid.
    InvalidIdentifier,
    /// The location, revision or variant is empty.
    InvalidResource,
    /// The generation counter is exhausted.
    GenerationExhausted,
}

impl fmt::Display for ResourceCacheError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidIdentifier => "Invalid application identifier",
            Self::InvalidResource => {
                "Application resource location, revision and variant are required"
            }
            Self::GenerationExhausted => "Application resource cache generations are exhausted",
        })
    }
}

impl std::error::Error for ResourceCacheError {}

impl<T> ResourceCache<T> {
    /// Looks up a loaded value by its current generation.
    pub fn get(&self, generation: u64) -> Option<&T> {
        self.entries
            .iter()
            .find(|entry| entry.generation == generation)?
            .value
            .as_ref()
    }

    /// Checks whether a pending or ready generation still belongs to this cache.
    pub fn contains_generation(&self, generation: u64) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.generation == generation)
    }

    /// Admits a value only for a current generation. Returns the previous value
    /// on success, or the unadmitted value on failure, for release by the caller.
    pub fn admit(&mut self, generation: u64, value: T) -> Result<Option<T>, T> {
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.generation == generation)
        else {
            return Err(value);
        };
        Ok(entry.value.replace(value))
    }

    /// Pending replacements supersede prior loads. Ready hits keep their
    /// generation and borrow the supplied key without retaining a new copy.
    pub fn resolve(
        &mut self,
        resource: ResourceIdentity<'_>,
    ) -> Result<ResourceResolution<T>, ResourceCacheError> {
        let (kind, value) = resource.identifier;
        if resource.location.is_empty()
            || resource.revision.is_empty()
            || resource.variant.is_empty()
        {
            return Err(ResourceCacheError::InvalidResource);
        }
        let value = kind
            .normalized_value(value)
            .map_err(|_| ResourceCacheError::InvalidIdentifier)?;
        let index = self.entries.iter().position(|entry| {
            entry.identifier.kind == kind
                && entry.identifier.value == value
                && entry.location == resource.location
                && entry.variant == resource.variant
        });
        if let Some(index) = index
            && self.entries[index].value.is_some()
            && self.entries[index].revision == resource.revision
        {
            let entry = self.entries.remove(index);
            let generation = entry.generation;
            self.entries.push(entry);
            return Ok(ResourceResolution {
                generation,
                retired: None,
            });
        }
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(ResourceCacheError::GenerationExhausted)?;
        let retired = index
            .or_else(|| (self.entries.len() == RESOURCE_CACHE_CAPACITY).then_some(0))
            .and_then(|index| self.entries.remove(index).value);
        self.generation = generation;
        self.entries.push(Entry {
            identifier: ApplicationIdentifier {
                kind,
                value: value.into(),
            },
            location: resource.location.into(),
            revision: resource.revision.into(),
            variant: resource.variant.into(),
            generation,
            value: None,
        });
        Ok(ResourceResolution {
            generation,
            retired,
        })
    }

    /// Removes matching resources in recency order, or all resources when the
    /// identifier is absent. Return the retired values to the caller for release
    /// after leaving any synchronization or borrow guard around the cache.
    pub fn invalidate(
        &mut self,
        identifier: Option<(IdentifierKind, &str)>,
    ) -> Result<Vec<T>, ResourceCacheError> {
        let identifier = identifier
            .map(|(kind, value)| kind.normalized_value(value).map(|value| (kind, value)))
            .transpose()
            .map_err(|_| ResourceCacheError::InvalidIdentifier)?;
        Ok(self
            .entries
            .extract_if(.., |entry| {
                identifier.is_none_or(|id| entry.identifier.parts() == id)
            })
            .filter_map(|entry| entry.value)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resource<'a>(location: &'a str, revision: &'a str) -> ResourceIdentity<'a> {
        ResourceIdentity {
            identifier: (IdentifierKind::Bundle, "com.example.app"),
            location,
            revision,
            variant: "icon:en",
        }
    }

    #[test]
    fn copies_revisions_and_variants_have_separate_identity() {
        let mut cache = ResourceCache::default();
        let first = cache.resolve(resource("/first", "1")).unwrap().generation;
        assert_eq!(cache.admit(first, first), Ok(None));
        assert_eq!(
            cache.resolve(resource("/first", "1")).unwrap().generation,
            first
        );
        let second = cache.resolve(resource("/second", "1")).unwrap().generation;
        let revised = cache.resolve(resource("/first", "2")).unwrap();
        assert_eq!(revised.retired, Some(first));
        assert_eq!(cache.admit(second, second), Ok(None));
        assert_eq!(
            cache.admit(revised.generation, revised.generation),
            Ok(None)
        );
        let localized = cache
            .resolve(ResourceIdentity {
                variant: "icon:ja",
                ..resource("/first", "2")
            })
            .unwrap()
            .generation;
        assert_eq!(cache.admit(localized, localized), Ok(None));
        let other = cache
            .resolve(ResourceIdentity {
                identifier: (IdentifierKind::Bundle, "com.example.other"),
                ..resource("/other", "1")
            })
            .unwrap()
            .generation;
        assert_eq!(
            cache
                .invalidate(Some(resource("/first", "1").identifier))
                .unwrap(),
            [second, revised.generation, localized]
        );
        assert!(cache.contains_generation(other));
        assert!(cache.get(other).is_none());
    }

    #[test]
    fn resolves_padded_identifiers_without_retaining_padding() {
        let mut cache = ResourceCache::default();
        let canonical = resource("/app", "1");
        let padding = " ".repeat(1024 * 1024);
        let padded = format!("{padding}{}{padding}", canonical.identifier.1);
        let generation = cache
            .resolve(ResourceIdentity {
                identifier: (canonical.identifier.0, &padded),
                ..canonical
            })
            .unwrap()
            .generation;
        assert_eq!(cache.entries[0].identifier.parts(), canonical.identifier);
        assert!(cache.entries[0].identifier.value.capacity() < 4096);
        assert_eq!(cache.admit(generation, generation), Ok(None));
        assert_eq!(cache.resolve(canonical).unwrap().generation, generation);
    }

    #[test]
    fn capacity_evicts_least_recently_used_and_global_invalidation_clears() {
        let mut cache = ResourceCache::default();
        let generations: Vec<_> = (0..RESOURCE_CACHE_CAPACITY)
            .map(|index| {
                cache
                    .resolve(resource(&index.to_string(), "1"))
                    .unwrap()
                    .generation
            })
            .collect();
        for &generation in &generations {
            if generation != generations[1] {
                assert_eq!(cache.admit(generation, generation), Ok(None));
            }
        }
        assert_eq!(
            cache.resolve(resource("0", "1")).unwrap().generation,
            generations[0]
        );
        let newest = cache.resolve(resource("new", "1")).unwrap();
        assert_eq!(newest.retired, None);
        assert_eq!(
            cache.admit(generations[1], generations[1]),
            Err(generations[1])
        );
        assert_eq!(cache.admit(newest.generation, newest.generation), Ok(None));
        let another = cache.resolve(resource("another", "1")).unwrap();
        assert_eq!(another.retired, Some(generations[2]));
        assert_eq!(cache.get(generations[0]), Some(&generations[0]));
        assert!(!cache.contains_generation(generations[2]));
        assert_eq!(
            cache.admit(another.generation, another.generation),
            Ok(None)
        );
        let mut expected = generations[3..].to_vec();
        expected.extend([generations[0], newest.generation, another.generation]);
        let clear = cache.invalidate(None).unwrap();
        assert_eq!(clear, expected);
        for generation in clear {
            assert!(!cache.contains_generation(generation));
        }
    }

    #[test]
    fn pending_replacements_and_invalidation_reject_old_loads_without_aba() {
        let mut cache = ResourceCache::default();
        let first = cache.resolve(resource("/first", "1")).unwrap().generation;
        let other = cache.resolve(resource("/other", "1")).unwrap().generation;
        assert!(cache.contains_generation(first));
        assert!(cache.get(first).is_none());
        let replacement = cache.resolve(resource("/first", "1")).unwrap();
        assert_eq!(replacement.retired, None);
        assert_eq!(cache.admit(first, first), Err(first));
        assert_eq!(
            cache.admit(replacement.generation, replacement.generation),
            Ok(None)
        );
        assert_eq!(cache.invalidate(None).unwrap(), [replacement.generation]);
        let current = cache.resolve(resource("/first", "1")).unwrap().generation;
        assert!(current > replacement.generation);
        for stale in [first, other, replacement.generation] {
            assert!(!cache.contains_generation(stale));
            assert_eq!(cache.admit(stale, stale), Err(stale));
        }
    }

    #[test]
    fn ready_hits_preserve_a_generation_for_concurrent_readers() {
        let mut cache = ResourceCache::default();
        let resource = resource("/first", "1");
        let first = cache.resolve(resource).unwrap().generation;
        assert_eq!(cache.admit(first, first), Ok(None));
        for _ in 0..64 {
            let hit = cache.resolve(resource).unwrap();
            assert_eq!(hit.generation, first);
            assert_eq!(hit.retired, None);
            assert_eq!(cache.get(hit.generation), Some(&first));
        }
        assert_eq!(cache.get(first), Some(&first));
    }

    #[test]
    fn exhaustion_preserves_the_ready_generation() {
        let mut cache = ResourceCache::default();
        let initial = resource("/first", "1");
        let first = cache.resolve(initial).unwrap().generation;
        assert_eq!(cache.admit(first, first), Ok(None));
        cache.generation = u64::MAX;
        assert_eq!(
            cache.resolve(resource("/new", "1")),
            Err(ResourceCacheError::GenerationExhausted)
        );
        assert_eq!(cache.get(first), Some(&first));
        assert_eq!(cache.resolve(initial).unwrap().generation, first);
        assert_eq!(cache.invalidate(None).unwrap(), [first]);
    }
}
