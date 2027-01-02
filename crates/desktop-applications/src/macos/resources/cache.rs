//! Bounded resources with generation-based load admission.
use crate::{ApplicationIdentifier, IdentifierKind};

/// How many resources a cache keeps.
pub(super) const RESOURCE_CACHE_CAPACITY: usize = 128;

/// Borrowed installation/revision/variant tokens from the source platform.
#[derive(Debug, Clone, Copy)]
pub(super) struct ResourceIdentity<'a> {
    /// The application.
    pub(super) identifier: (IdentifierKind, &'a str),
    /// Where the application is installed.
    pub(super) location: &'a str,
    /// A token that changes when the installation changes.
    pub(super) revision: &'a str,
    /// A token for the kind of resource, such as an icon size or language.
    pub(super) variant: &'a str,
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
pub(super) struct ResourceCache<T> {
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
pub(super) struct ResourceResolution<T> {
    /// The key for loading or reading the value.
    pub(super) generation: u64,
    /// The value that was removed to make room.
    pub(super) retired: Option<T>,
}

/// Why a cache request failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ResourceCacheError {
    /// The application identifier is invalid.
    InvalidIdentifier,
    /// The location, revision or variant is empty.
    InvalidResource,
    /// The generation counter is exhausted.
    GenerationExhausted,
}

impl<T> ResourceCache<T> {
    /// Looks up a loaded value by its current generation.
    pub(super) fn get(&self, generation: u64) -> Option<&T> {
        self.entries
            .iter()
            .find(|entry| entry.generation == generation)?
            .value
            .as_ref()
    }

    /// Checks whether a pending or ready generation still belongs to this cache.
    pub(super) fn contains_generation(&self, generation: u64) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.generation == generation)
    }

    /// Admits a value only for a current generation. Returns the previous value
    /// on success, or the unadmitted value on failure, for release by the caller.
    pub(super) fn admit(&mut self, generation: u64, value: T) -> Result<Option<T>, T> {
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
    pub(super) fn resolve(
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
    pub(super) fn invalidate(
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
mod tests;
