use std::{cell::RefCell, rc::Rc};

use desktop_applications::{ApplicationResourceCache, ApplicationResourceIdentity, IdentifierKind};
use dispatch2::MainThreadBound;
use objc2::{
    MainThreadMarker, Message,
    rc::{Retained, autoreleasepool},
};
use objc2_app_kit::{NSApplication, NSImage, NSWorkspace};
use objc2_foundation::{NSFileManager, NSLocale, NSNotificationCenter, NSString, NSURL};

use crate::{
    ApplicationEventSubscription, bundle_identifier_matches,
    bundle_metadata::{
        InstalledName, MAX_NAME_BYTES, ResourceProbe, installed_name_at_url, resource_probe,
    },
    copy_string, installed_application_url, observe_resource_changes,
    running_display_name_with_bundle_identifier,
};

/// Main-thread display names and native icons with an independently owned cache.
pub struct ApplicationResources {
    _observation: Option<ApplicationEventSubscription>,
    source: WorkspaceResources,
    cache: Rc<ResourceCache>,
}

impl ApplicationResources {
    /// Retains the supplied workspace and observes its lifecycle notifications
    /// and changes to the current locale until this owner is dropped.
    pub fn new(main_thread: MainThreadMarker, workspace: &NSWorkspace) -> Self {
        autoreleasepool(|_| {
            let cache = Rc::new(ResourceCache::default());
            let observed_cache = MainThreadBound::new(Rc::downgrade(&cache), main_thread);
            let observation = observe_resource_changes(
                main_thread,
                Some(&workspace.notificationCenter()),
                Some(&NSNotificationCenter::defaultCenter()),
                move |identifier| {
                    if let Some(main_thread) = MainThreadMarker::new()
                        && let Some(cache) = observed_cache.get(main_thread).upgrade()
                    {
                        autoreleasepool(|_| cache.invalidate(identifier.as_deref()));
                    }
                },
            );
            Self {
                _observation: observation,
                source: WorkspaceResources {
                    workspace: workspace.retain(),
                    main_thread,
                },
                cache,
            }
        })
    }

    /// Looks up a fresh running name before consulting the registered installation.
    pub fn display_name(&self, bundle_identifier: &str) -> Option<String> {
        autoreleasepool(|_| self.cache.display_name(&self.source, bundle_identifier))
    }

    /// Returns an independently retained icon for the registered installation.
    pub fn icon(&self, bundle_identifier: &str) -> Option<Retained<NSImage>> {
        autoreleasepool(|_| self.cache.icon(&self.source, bundle_identifier))
    }

    /// Clears all copies and variants for an identifier, or the whole cache.
    /// An invalid identifier leaves cached resources intact.
    pub fn invalidate(&self, bundle_identifier: Option<&str>) {
        autoreleasepool(|_| self.cache.invalidate(bundle_identifier));
    }
}

trait ResourceSource {
    fn running_display_name(&self, identifier: &str) -> Option<String>;
    fn installed_application_url(&self, identifier: &str) -> Option<Retained<NSURL>>;
    fn icon(&self, url: &NSURL) -> Option<Retained<NSImage>>;
    fn probe(&self, url: &NSURL, include_icon: bool) -> Option<ResourceProbe>;
    fn installed_info(&self, url: &NSURL, identifier_only: bool) -> InstalledName;
    fn variant_context(&self, include_icon: bool) -> String;
}

struct WorkspaceResources {
    workspace: Retained<NSWorkspace>,
    main_thread: MainThreadMarker,
}

impl ResourceSource for WorkspaceResources {
    fn running_display_name(&self, identifier: &str) -> Option<String> {
        running_display_name_with_bundle_identifier(identifier, MAX_NAME_BYTES)
    }

    fn installed_application_url(&self, identifier: &str) -> Option<Retained<NSURL>> {
        installed_application_url(&self.workspace, identifier)
    }

    fn icon(&self, url: &NSURL) -> Option<Retained<NSImage>> {
        if !url.isFileURL() {
            return None;
        }
        let path = url.path()?;
        NSFileManager::defaultManager()
            .fileExistsAtPath(&path)
            .then(|| self.workspace.iconForFile(&path))
    }

    fn probe(&self, url: &NSURL, include_icon: bool) -> Option<ResourceProbe> {
        resource_probe(url, include_icon)
    }

    fn installed_info(&self, url: &NSURL, identifier_only: bool) -> InstalledName {
        installed_name_at_url(url, identifier_only).unwrap_or_default()
    }

    fn variant_context(&self, include_icon: bool) -> String {
        let locale = copy_string(&NSLocale::currentLocale().localeIdentifier());
        let languages = NSLocale::preferredLanguages()
            .to_vec()
            .iter()
            .map(|language| copy_string(language))
            .collect::<Vec<_>>()
            .join(",");
        if include_icon {
            let appearance = application_appearance(self.main_thread);
            format!("{appearance}:{locale}:{languages}")
        } else {
            format!("{locale}:{languages}")
        }
    }
}

fn application_appearance(_main_thread: MainThreadMarker) -> String {
    unsafe extern "C" {
        static mut NSApp: *const NSApplication;
    }
    // SAFETY: The main-thread marker permits reading this AppKit global. When
    // present, the shared application stays alive through the appearance query.
    unsafe { NSApp.as_ref() }.map_or_else(
        || "default".into(),
        |application| copy_string(&application.effectiveAppearance().name()),
    )
}

enum Resource {
    DisplayName(String),
    Icon(Retained<NSImage>),
}

#[derive(Default)]
struct ResourceCache {
    state: RefCell<ApplicationResourceCache<Rc<Resource>>>,
}

impl ResourceCache {
    fn display_name(&self, source: &impl ResourceSource, identifier: &str) -> Option<String> {
        let identifier = IdentifierKind::Bundle.normalized_value(identifier).ok()?;
        source.running_display_name(identifier).or_else(|| {
            match self
                .registered_resource(source, identifier, false)?
                .as_ref()
            {
                Resource::DisplayName(name) => Some(name.clone()),
                Resource::Icon(_) => None,
            }
        })
    }

    fn icon(&self, source: &impl ResourceSource, identifier: &str) -> Option<Retained<NSImage>> {
        let identifier = IdentifierKind::Bundle.normalized_value(identifier).ok()?;
        match self.registered_resource(source, identifier, true)?.as_ref() {
            Resource::Icon(image) => Some(image.clone()),
            Resource::DisplayName(_) => None,
        }
    }

    fn invalidate(&self, identifier: Option<&str>) {
        let retired = self
            .state
            .borrow_mut()
            .invalidate(identifier.map(|identifier| (IdentifierKind::Bundle, identifier)));
        drop(retired);
    }

    fn registered_resource(
        &self,
        source: &impl ResourceSource,
        identifier: &str,
        include_icon: bool,
    ) -> Option<Rc<Resource>> {
        let Some(url) = source.installed_application_url(identifier) else {
            self.invalidate(Some(identifier));
            return None;
        };
        let probe = source.probe(&url, include_icon);
        let load = || {
            let info = if include_icon && let Some(probe) = &probe {
                InstalledName {
                    identifier: probe.identifier.clone(),
                    display_name: None,
                }
            } else {
                source.installed_info(&url, include_icon)
            };
            if info
                .identifier
                .as_deref()
                .and_then(|value| IdentifierKind::Bundle.normalized_value(value).ok())
                .is_some_and(|current| {
                    current != identifier
                        && !bundle_identifier_matches(
                            &NSString::from_str(current),
                            &NSString::from_str(identifier),
                        )
                })
            {
                self.invalidate(Some(identifier));
                return None;
            }
            if include_icon {
                source.icon(&url).map(Resource::Icon)
            } else {
                info.display_name.map(Resource::DisplayName)
            }
        };
        let Some(probe) = probe.as_ref() else {
            self.invalidate(Some(identifier));
            return load().map(Rc::new);
        };
        let Some(location) = url.URLByStandardizingPath().and_then(|url| url.path()) else {
            return load().map(Rc::new);
        };
        let location = copy_string(&location);
        let kind = if include_icon { "icon" } else { "displayName" };
        let variant = format!("{kind}:{}", source.variant_context(include_icon));
        self.cached_value(
            ApplicationResourceIdentity {
                identifier: (IdentifierKind::Bundle, identifier),
                location: &location,
                revision: &probe.revision,
                variant: &variant,
            },
            || {
                let value = load()?;
                let current = source.probe(&url, include_icon)?;
                (current.revision == probe.revision).then_some(value)
            },
        )
    }

    fn cached_value(
        &self,
        identity: ApplicationResourceIdentity<'_>,
        load: impl FnOnce() -> Option<Resource>,
    ) -> Option<Rc<Resource>> {
        let resolution = self.state.borrow_mut().resolve(identity);
        let Ok(resolution) = resolution else {
            return load().map(Rc::new);
        };
        let generation = resolution.generation;
        if let Some(retired) = resolution.retired {
            // Releasing an evicted native image can reenter this cache.
            drop(retired);
            if !self.state.borrow().contains_generation(generation) {
                return None;
            }
        }
        let cached = self.state.borrow().get(generation).cloned();
        if cached.is_some() {
            return cached;
        }
        let value = Rc::new(load()?);
        let admission = self.state.borrow_mut().admit(generation, Rc::clone(&value));
        drop(admission.ok()?);
        Some(value)
    }
}

#[cfg(test)]
mod tests;
