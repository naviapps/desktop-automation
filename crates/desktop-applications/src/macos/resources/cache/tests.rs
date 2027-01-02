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

fn accented_resource() -> ResourceIdentity<'static> {
    ResourceIdentity {
        identifier: (IdentifierKind::Bundle, "com.example.é"),
        location: "/Sélection.app",
        revision: "révision",
        variant: "name:français",
    }
}

#[test]
fn a_missing_value_is_retried_and_retired_generations_cannot_be_admitted() {
    let mut cache = ResourceCache::default();
    let resource = accented_resource();
    let missed = cache.resolve(resource).unwrap().generation;
    let retry = cache.resolve(resource).unwrap();
    assert!(missed < retry.generation);
    assert_eq!(retry.retired, None);
    assert_eq!(cache.admit(missed, "stale"), Err("stale"));
    assert_eq!(cache.admit(retry.generation, "loaded"), Ok(None));
    assert_eq!(
        cache.admit(retry.generation, "refreshed"),
        Ok(Some("loaded"))
    );

    let hit = cache.resolve(resource).unwrap();
    assert_eq!(hit.generation, retry.generation);
    assert_eq!(hit.retired, None);
    assert_eq!(cache.get(hit.generation), Some(&"refreshed"));
    assert_eq!(cache.invalidate(None).unwrap(), ["refreshed"]);
    assert!(cache.resolve(resource).unwrap().generation > hit.generation);
    assert_eq!(cache.admit(hit.generation, "stale"), Err("stale"));
}

#[test]
fn cache_keys_use_exact_spelling_for_every_identity_component() {
    let mut cache = ResourceCache::default();
    let original = accented_resource();
    let identifier = ResourceIdentity {
        identifier: (IdentifierKind::Bundle, "com.example.e\u{301}"),
        ..original
    };
    let location = ResourceIdentity {
        location: "/Se\u{301}lection.app",
        ..original
    };
    let variant = ResourceIdentity {
        variant: "name:franc\u{327}ais",
        ..original
    };
    let revision = ResourceIdentity {
        revision: "re\u{301}vision",
        ..original
    };
    let mut generations = Vec::new();
    for resource in [original, identifier, location, variant] {
        let resolved = cache.resolve(resource).unwrap();
        assert!(resolved.retired.is_none());
        let next = resolved.generation;
        assert_eq!(cache.admit(next, next), Ok(None));
        generations.push(next);
    }

    let revised = cache.resolve(revision).unwrap();
    assert_eq!(revised.retired, Some(generations[0]));
    assert_eq!(
        cache.admit(revised.generation, revised.generation),
        Ok(None)
    );
    let invalidated = cache.invalidate(Some(original.identifier)).unwrap();
    assert_eq!(
        invalidated,
        [generations[2], generations[3], revised.generation]
    );
    assert_eq!(cache.get(generations[1]), Some(&generations[1]));
}

#[test]
fn rejected_keys_and_identifier_filters_leave_ready_generations_current() {
    let mut cache = ResourceCache::default();
    let resource = accented_resource();
    let initial = cache.resolve(resource).unwrap().generation;
    assert_eq!(cache.admit(initial, initial), Ok(None));

    for invalid in [
        ResourceIdentity {
            location: "",
            ..resource
        },
        ResourceIdentity {
            revision: "",
            ..resource
        },
        ResourceIdentity {
            variant: "",
            ..resource
        },
    ] {
        assert_eq!(
            cache.resolve(invalid),
            Err(ResourceCacheError::InvalidResource)
        );
        assert_eq!(cache.resolve(resource).unwrap().generation, initial);
    }
    for invalid in [" \n", "com.example\0.app"] {
        let identifier = (IdentifierKind::Bundle, invalid);
        assert_eq!(
            cache.resolve(ResourceIdentity {
                identifier,
                ..resource
            }),
            Err(ResourceCacheError::InvalidIdentifier)
        );
        assert_eq!(
            cache.invalidate(Some(identifier)),
            Err(ResourceCacheError::InvalidIdentifier)
        );
        assert_eq!(cache.resolve(resource).unwrap().generation, initial);
    }

    let distinct = (IdentifierKind::Bundle, "com.example.e\u{301}");
    assert!(cache.invalidate(Some(distinct)).unwrap().is_empty());
    assert_eq!(
        cache.invalidate(Some(resource.identifier)).unwrap(),
        [initial]
    );
    assert_eq!(cache.resolve(resource).unwrap().generation, initial + 1);
    assert_eq!(cache.admit(initial, initial), Err(initial));
}
