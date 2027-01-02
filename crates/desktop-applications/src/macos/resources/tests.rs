use std::{
    cell::Cell,
    fs,
    path::PathBuf,
    ptr,
    time::{SystemTime, UNIX_EPOCH},
};

use super::cache::RESOURCE_CACHE_CAPACITY;
use objc2::{AnyThread, define_class, msg_send, rc::Weak};

use super::*;

const APP: &str = "com.example.app";
const OTHER: &str = "com.example.other";

struct TestSource<'a> {
    running: &'a dyn Fn(&str) -> Option<String>,
    registered: &'a dyn Fn(&str) -> Option<Retained<NSURL>>,
    load_icon: &'a dyn Fn(&NSURL) -> Option<Retained<NSImage>>,
    probe: &'a dyn Fn(&NSURL, bool) -> Option<ResourceProbe>,
    load_info: &'a dyn Fn(&NSURL, bool) -> InstalledName,
    context: &'a dyn Fn(bool) -> String,
}

impl ResourceSource for TestSource<'_> {
    fn running_display_name(&self, identifier: &str) -> Option<String> {
        (self.running)(identifier)
    }

    fn installed_application_url(&self, identifier: &str) -> Option<Retained<NSURL>> {
        (self.registered)(identifier)
    }

    fn icon(&self, url: &NSURL) -> Option<Retained<NSImage>> {
        (self.load_icon)(url)
    }

    fn probe(&self, url: &NSURL, include_icon: bool) -> Option<ResourceProbe> {
        (self.probe)(url, include_icon)
    }

    fn installed_info(&self, url: &NSURL, identifier_only: bool) -> InstalledName {
        (self.load_info)(url, identifier_only)
    }

    fn variant_context(&self, include_icon: bool) -> String {
        (self.context)(include_icon)
    }
}

fn source() -> TestSource<'static> {
    TestSource {
        running: &|_| None,
        registered: &|identifier| Some(directory_url(&format!("/fixtures/{identifier}.app"))),
        load_icon: &|_| Some(NSImage::new()),
        probe: &|_, _| Some(probe("1", None)),
        load_info: &|_, _| InstalledName::default(),
        context: &|_| "en_US:en".into(),
    }
}

fn directory_url(path: &str) -> Retained<NSURL> {
    NSURL::fileURLWithPath_isDirectory(&NSString::from_str(path), true)
}

fn probe(revision: &str, identifier: Option<&str>) -> ResourceProbe {
    ResourceProbe {
        revision: revision.into(),
        identifier: identifier.map(str::to_owned),
    }
}

fn name(identifier: Option<&str>, display_name: &str) -> InstalledName {
    InstalledName {
        identifier: identifier.map(str::to_owned),
        display_name: Some(display_name.into()),
    }
}

fn assert_icon(actual: Option<Retained<NSImage>>, expected: &NSImage) {
    assert!(ptr::eq(&*actual.unwrap(), expected));
}

#[test]
fn running_names_are_fresh_and_take_precedence_over_registered_installations() {
    let cache = LoadedResources::default();
    let running = Cell::new(Some("  Running Copy  \n"));
    let installed = Cell::new(true);
    let lookups = Cell::new(0);
    let loads = Cell::new(0);
    let source = TestSource {
        running: &|identifier| {
            assert_eq!(identifier, APP);
            running.get().map(str::to_owned)
        },
        registered: &|identifier| {
            assert_eq!(identifier, APP);
            lookups.set(lookups.get() + 1);
            installed
                .get()
                .then(|| directory_url("/fixtures/Selected.app"))
        },
        load_info: &|_, identifier_only| {
            assert!(!identifier_only);
            loads.set(loads.get() + 1);
            name(Some(APP), "Registered Copy")
        },
        ..source()
    };

    assert_eq!(
        cache.display_name(&source, "\u{2003}com.example.app\n"),
        running.get().map(str::to_owned)
    );
    running.set(Some("Renamed Running Copy"));
    assert_eq!(cache.display_name(&source, APP).as_deref(), running.get());
    assert_eq!(lookups.get(), 0);

    running.set(None);
    for query in [APP, " com.example.app\n"] {
        assert_eq!(
            cache.display_name(&source, query).as_deref(),
            Some("Registered Copy")
        );
    }
    assert_eq!(lookups.get(), 2);
    assert_eq!(loads.get(), 1);
    installed.set(false);
    assert_eq!(cache.display_name(&source, APP), None);
    assert_eq!(cache.display_name(&source, " \n"), None);
    assert!(cache.icon(&source, "com.example.\0app").is_none());
    assert_eq!(lookups.get(), 3);
    installed.set(true);
    assert_eq!(
        cache.display_name(&source, APP).as_deref(),
        Some("Registered Copy")
    );
    assert_eq!(loads.get(), 2);
}

#[test]
fn icon_loads_are_retried_and_follow_the_registered_copy_and_revision() {
    let cache = LoadedResources::default();
    let installed = Cell::new(Some("/fixtures/First.app"));
    let revision = Cell::new("1");
    let loads = Cell::new(0);
    let source = TestSource {
        registered: &|_| installed.get().map(directory_url),
        probe: &|_, include_icon| {
            assert!(include_icon);
            Some(probe(revision.get(), Some("\u{2003}com.example.app\n")))
        },
        load_icon: &|url| {
            assert_eq!(url.path().unwrap().to_string(), installed.get().unwrap());
            loads.set(loads.get() + 1);
            (loads.get() != 1).then(NSImage::new)
        },
        load_info: &|_, _| panic!("an icon probe supplies identifier metadata"),
        ..source()
    };

    assert!(cache.icon(&source, APP).is_none());
    let first = cache.icon(&source, APP).unwrap();
    assert_icon(cache.icon(&source, APP), &first);
    assert_eq!(loads.get(), 2);

    installed.set(Some("/fixtures/Second.app"));
    let second = cache.icon(&source, APP).unwrap();
    assert!(!ptr::eq(&*first, &*second));
    installed.set(Some("/fixtures/First.app"));
    assert_icon(cache.icon(&source, APP), &first);
    revision.set("2");
    let revised = cache.icon(&source, APP).unwrap();
    assert!(!ptr::eq(&*first, &*revised));

    installed.set(None);
    assert!(cache.icon(&source, APP).is_none());
    installed.set(Some("/fixtures/First.app"));
    let reinstalled = cache.icon(&source, APP).unwrap();
    assert!(!ptr::eq(&*revised, &*reinstalled));
    assert_eq!(loads.get(), 5);
}

#[test]
fn missing_probe_loads_uncached_and_rejects_only_readable_mismatched_identifiers() {
    let cache = LoadedResources::default();
    let identifier = Cell::new(Some(APP));
    let revision = Cell::new(Some("1"));
    let display_name = Cell::new("Original");
    let icon_loads = Cell::new(0);
    let source = TestSource {
        probe: &|_, _| {
            revision
                .get()
                .map(|revision| probe(revision, identifier.get()))
        },
        load_icon: &|_| {
            icon_loads.set(icon_loads.get() + 1);
            Some(NSImage::new())
        },
        load_info: &|_, _| name(identifier.get(), display_name.get()),
        ..source()
    };

    assert_eq!(
        cache.display_name(&source, APP).as_deref(),
        Some("Original")
    );
    let original = cache.icon(&source, APP).unwrap();
    revision.set(None);
    identifier.set(Some(OTHER));
    assert_eq!(cache.display_name(&source, APP), None);
    assert!(cache.icon(&source, APP).is_none());
    assert_eq!(icon_loads.get(), 1);

    identifier.set(None);
    display_name.set("Filename Fallback");
    assert_eq!(
        cache.display_name(&source, APP).as_deref(),
        Some("Filename Fallback")
    );
    let fallback = cache.icon(&source, APP).unwrap();
    assert!(!ptr::eq(&*original, &*fallback));
    assert!(!ptr::eq(&*fallback, &*cache.icon(&source, APP).unwrap()));

    revision.set(Some("1"));
    identifier.set(Some(" \n"));
    display_name.set("Restored");
    assert_eq!(
        cache.display_name(&source, APP).as_deref(),
        Some("Restored")
    );
    let restored = cache.icon(&source, APP).unwrap();
    assert!(!ptr::eq(&*original, &*restored));
    assert_icon(cache.icon(&source, APP), &restored);
    assert_eq!(icon_loads.get(), 4);
}

#[test]
fn variants_refresh_independently_and_invalidation_clears_all_variants_of_a_match() {
    let cache = LoadedResources::default();
    let appearance = Cell::new("light");
    let locale = Cell::new("en_US");
    let preferred = Cell::new("en,ja");
    let revision = Cell::new("icon-1");
    let display_name = Cell::new("Original");
    let source = TestSource {
        probe: &|_, include_icon| {
            Some(probe(
                if include_icon {
                    revision.get()
                } else {
                    "name-1"
                },
                None,
            ))
        },
        context: &|include_icon| {
            format!(
                "{}:{}:{}",
                if include_icon {
                    appearance.get()
                } else {
                    "name"
                },
                locale.get(),
                preferred.get()
            )
        },
        load_info: &|_, _| name(None, display_name.get()),
        ..source()
    };

    let light = cache.icon(&source, APP).unwrap();
    assert_eq!(
        cache.display_name(&source, APP).as_deref(),
        Some("Original")
    );
    appearance.set("dark");
    let dark = cache.icon(&source, APP).unwrap();
    let unrelated = cache.icon(&source, OTHER).unwrap();
    display_name.set("Changed");
    assert!(!ptr::eq(&*light, &*dark));
    revision.set("icon-2");
    let revised = cache.icon(&source, APP).unwrap();
    assert!(!ptr::eq(&*dark, &*revised));
    assert_eq!(
        cache.display_name(&source, APP).as_deref(),
        Some("Original")
    );
    locale.set("ja_JP");
    assert_eq!(cache.display_name(&source, APP).as_deref(), Some("Changed"));
    preferred.set("ja,en");
    display_name.set("Preferred");
    assert_eq!(
        cache.display_name(&source, APP).as_deref(),
        Some("Preferred")
    );

    preferred.set("en,ja");
    locale.set("en_US");
    revision.set("icon-1");
    assert_icon(cache.icon(&source, OTHER), &unrelated);
    revision.set("icon-2");
    let unrelated = cache.icon(&source, OTHER).unwrap();
    for invalid in ["", " \n", "com.example\0.app"] {
        cache.invalidate(Some(invalid));
        assert_icon(cache.icon(&source, APP), &revised);
    }
    cache.invalidate(Some("\u{2003}com.example.app\n"));
    assert!(!ptr::eq(&*revised, &*cache.icon(&source, APP).unwrap()));
    assert_icon(cache.icon(&source, OTHER), &unrelated);
    assert_eq!(
        cache.display_name(&source, APP).as_deref(),
        Some("Preferred")
    );
    appearance.set("light");
    revision.set("icon-1");
    assert!(!ptr::eq(&*light, &*cache.icon(&source, APP).unwrap()));
    appearance.set("dark");
    revision.set("icon-2");
    cache.invalidate(None);
    assert!(!ptr::eq(&*unrelated, &*cache.icon(&source, OTHER).unwrap()));
}

#[test]
fn invalidation_during_an_icon_load_discards_the_retired_generation() {
    let cache = LoadedResources::default();
    let invalidate_on_load = Cell::new(true);
    let icon = NSImage::new();
    let loads = Cell::new(0);
    let source = TestSource {
        load_icon: &|_| {
            loads.set(loads.get() + 1);
            if invalidate_on_load.replace(false) {
                cache.invalidate(Some(APP));
            }
            Some(icon.clone())
        },
        ..source()
    };

    assert!(cache.icon(&source, APP).is_none());
    assert_icon(cache.icon(&source, APP), &icon);
    assert_icon(cache.icon(&source, APP), &icon);
    assert_eq!(loads.get(), 2);
}

struct InvalidateOnRelease(std::rc::Weak<LoadedResources>);

impl Drop for InvalidateOnRelease {
    fn drop(&mut self) {
        if let Some(cache) = self.0.upgrade() {
            cache.invalidate(None);
        }
    }
}

define_class!(
    // SAFETY: The fixture uses NSImage's initializer and stays on the cache's thread.
    #[unsafe(super(NSImage))]
    #[name = "NAVDesktopApplicationsInvalidatingImageFixture"]
    #[ivars = InvalidateOnRelease]
    struct InvalidatingImage;
);

fn invalidating_image(cache: &Rc<LoadedResources>) -> Retained<NSImage> {
    let image = InvalidatingImage::alloc().set_ivars(InvalidateOnRelease(Rc::downgrade(cache)));
    // SAFETY: This calls NSImage's initializer on an instance of its fixture subclass.
    let image: Retained<InvalidatingImage> = unsafe { msg_send![super(image), init] };
    Retained::into_super(image)
}

#[test]
fn releasing_an_invalidated_icon_can_invalidate_remaining_entries() {
    let cache = Rc::new(LoadedResources::default());
    let image = invalidating_image(&cache);
    let weak_image = Weak::from_retained(&image);
    let image = Cell::new(Some(image));
    let first = TestSource {
        load_icon: &|_| image.take(),
        ..source()
    };
    assert!(cache.icon(&first, APP).is_some());
    let other = cache.icon(&source(), OTHER).unwrap();

    cache.invalidate(Some(APP));
    assert!(weak_image.load().is_none());
    assert!(!ptr::eq(&*other, &*cache.icon(&source(), OTHER).unwrap()));
}

#[test]
fn releasing_an_evicted_icon_can_invalidate_before_the_next_load() {
    let cache = Rc::new(LoadedResources::default());
    let image = invalidating_image(&cache);
    let weak_image = Weak::from_retained(&image);
    let image = Cell::new(Some(image));
    let first = TestSource {
        load_icon: &|_| image.take(),
        ..source()
    };
    assert!(cache.icon(&first, APP).is_some());
    assert!(weak_image.load().is_some());

    for index in 1..RESOURCE_CACHE_CAPACITY {
        let identifier = format!("com.example.cache.{index}");
        assert!(cache.icon(&source(), &identifier).is_some());
    }
    let loads = Cell::new(0);
    let next = TestSource {
        load_icon: &|_| {
            loads.set(loads.get() + 1);
            Some(NSImage::new())
        },
        ..source()
    };
    assert!(cache.icon(&next, OTHER).is_none());
    assert!(weak_image.load().is_none());
    assert_eq!(loads.get(), 0);

    assert!(cache.icon(&next, OTHER).is_some());
    assert_eq!(loads.get(), 1);
}

#[test]
fn stale_registration_rejects_replaced_plists_and_recovers_after_reinstallation() {
    let fixture = BundleFixture::new();
    fixture.write_info("Info.plist", OTHER, "Base");
    fixture.write_info(
        "Info-macos.plist",
        "\u{2003}com.example.app\u{3000}",
        "Platform",
    );
    let url = directory_url(fixture.application().to_str().unwrap());
    let cache = LoadedResources::default();
    let replace_on_load = Cell::new(false);
    let running = Cell::new(None);
    let source = TestSource {
        running: &|_| running.get().map(str::to_owned),
        registered: &|_| Some(url.clone()),
        probe: &resource_probe,
        load_info: &|url, identifier_only| {
            let info = installed_name_at_url(url, identifier_only).unwrap_or_default();
            if replace_on_load.replace(false) {
                fixture.write_info("Info-macos.plist", OTHER, "Replacement");
            }
            info
        },
        load_icon: &|_| fixture.application().is_dir().then(NSImage::new),
        ..source()
    };

    assert_eq!(
        cache.display_name(&source, APP).as_deref(),
        Some("Platform")
    );
    cache.invalidate(Some(APP));
    replace_on_load.set(true);
    assert_eq!(cache.display_name(&source, APP), None);
    assert_eq!(cache.display_name(&source, APP), None);
    assert!(cache.icon(&source, APP).is_none());
    running.set(Some("Running Original"));
    assert_eq!(
        cache.display_name(&source, APP).as_deref(),
        Some("Running Original")
    );
    running.set(None);
    assert_eq!(
        cache.display_name(&source, OTHER).as_deref(),
        Some("Replacement")
    );
    assert!(cache.icon(&source, OTHER).is_some());

    fs::remove_file(fixture.application().join("Contents/Info-macos.plist")).unwrap();
    assert_eq!(cache.display_name(&source, OTHER).as_deref(), Some("Base"));
    fs::remove_dir_all(fixture.application()).unwrap();
    assert_eq!(cache.display_name(&source, OTHER), None);
    assert!(cache.icon(&source, OTHER).is_none());
    fixture.write_info("Info.plist", APP, "Reinstalled");
    assert_eq!(
        cache.display_name(&source, APP).as_deref(),
        Some("Reinstalled")
    );
    assert!(cache.icon(&source, APP).is_some());
}

#[test]
fn cached_names_refresh_after_in_place_nonlocalized_edits() {
    let fixture = BundleFixture::new();
    fixture.write_info("Info.plist", APP, "Base");
    let resources = fixture.application().join("Contents/Resources");
    fs::create_dir_all(&resources).unwrap();
    let strings = resources.join("InfoPlist.strings");
    fs::write(&strings, r#""CFBundleDisplayName" = "First";"#).unwrap();
    let modified = strings.metadata().unwrap().modified().unwrap();
    let url = directory_url(fixture.application().to_str().unwrap());
    let cache = LoadedResources::default();
    let source = TestSource {
        registered: &|_| Some(url.clone()),
        probe: &resource_probe,
        load_info: &|url, identifier_only| {
            installed_name_at_url(url, identifier_only).unwrap_or_default()
        },
        ..source()
    };
    assert_eq!(cache.display_name(&source, APP).as_deref(), Some("First"));
    fs::write(&strings, r#""CFBundleDisplayName" = "Later";"#).unwrap();
    fs::File::options()
        .write(true)
        .open(&strings)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_eq!(cache.display_name(&source, APP).as_deref(), Some("Later"));
}

#[test]
fn revision_change_during_an_icon_load_discards_the_outdated_value() {
    let cache = LoadedResources::default();
    let revision = Cell::new("original");
    let loads = Cell::new(0);
    let source = TestSource {
        probe: &|_, _| Some(probe(revision.get(), Some(APP))),
        load_icon: &|_| {
            loads.set(loads.get() + 1);
            revision.set("replacement");
            Some(NSImage::new())
        },
        ..source()
    };
    assert!(cache.icon(&source, APP).is_none());
    let current = cache.icon(&source, APP).unwrap();
    assert_icon(cache.icon(&source, APP), &current);
    assert_eq!(loads.get(), 2);
}

struct BundleFixture(PathBuf);

impl BundleFixture {
    fn new() -> Self {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "desktop-applications-resources-{}-{time}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn application(&self) -> PathBuf {
        self.0.join("Selected.app")
    }

    fn write_info(&self, plist: &str, identifier: &str, display_name: &str) {
        let contents = self.application().join("Contents");
        fs::create_dir_all(&contents).unwrap();
        let temporary = contents.join("fixture.plist.tmp");
        fs::write(
            &temporary,
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{identifier}</string>
<key>CFBundleDisplayName</key><string>{display_name}</string>
</dict></plist>"#,
            ),
        )
        .unwrap();
        fs::rename(temporary, contents.join(plist)).unwrap();
    }
}

impl Drop for BundleFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
