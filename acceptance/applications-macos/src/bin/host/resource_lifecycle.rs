use std::{
    collections::HashSet,
    fs,
    path::Path,
    ptr::{self, NonNull},
    sync::{Mutex, PoisonError},
};

use block2::DynBlock;
use desktop_applications::macos::{ApplicationResources, NSRunningApplication, NSURL, NSWorkspace};
use objc2::{
    AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send,
    rc::{Retained, Weak},
    runtime::{AnyObject, ProtocolObject},
};
use objc2_app_kit::{
    NSImage, NSWorkspaceApplicationKey, NSWorkspaceDidLaunchApplicationNotification,
    NSWorkspaceDidTerminateApplicationNotification,
};
use objc2_foundation::{
    NSDictionary, NSNotification, NSNotificationCenter, NSNotificationName, NSObjectProtocol,
    NSOperationQueue, NSSize, NSString,
};

use super::{AcceptanceResult, Fixture, require};

define_class!(
    // SAFETY: The fixture forwards the inherited observer selectors to Foundation.
    #[unsafe(super(NSNotificationCenter))]
    #[name = "NAVDesktopApplicationsAcceptanceResourceCenter"]
    #[ivars = Mutex<HashSet<usize>>]
    struct ResourceCenter;

    impl ResourceCenter {
        #[unsafe(method_id(addObserverForName:object:queue:usingBlock:))]
        fn add(
            &self,
            name: Option<&NSNotificationName>,
            object: Option<&AnyObject>,
            queue: Option<&NSOperationQueue>,
            block: &DynBlock<dyn Fn(NonNull<NSNotification>)>,
        ) -> Retained<ProtocolObject<dyn NSObjectProtocol>> {
            // SAFETY: Forward the registration's arguments to the inherited selector.
            let token: Retained<ProtocolObject<dyn NSObjectProtocol>> = unsafe {
                msg_send![super(self), addObserverForName: name, object: object, queue: queue, usingBlock: block]
            };
            self.ivars()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(Retained::as_ptr(&token).addr());
            token
        }

        #[unsafe(method(removeObserver:))]
        fn remove(&self, observer: &AnyObject) {
            // SAFETY: The caller supplies a Foundation registration token.
            let _: () = unsafe { msg_send![super(self), removeObserver: observer] };
            self.ivars()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&ptr::from_ref(observer).addr());
        }
    }
);

impl ResourceCenter {
    fn observer_count(&self) -> usize {
        self.ivars()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

struct Installation {
    identifier: Retained<NSString>,
    url: Retained<NSURL>,
}

impl Installation {
    fn create(root: &Path, identifier: &str, name: &str) -> AcceptanceResult<Self> {
        let bundle = root.join(format!("{identifier}.app"));
        fs::create_dir(&bundle)?;
        let contents = bundle.join("Contents");
        fs::create_dir(&contents)?;
        fs::write(
            contents.join("Info.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{identifier}</string>
<key>CFBundleDisplayName</key><string>{name}</string>
</dict></plist>"#
            ),
        )?;
        Ok(Self {
            identifier: NSString::from_str(identifier),
            url: NSURL::from_directory_path(&bundle).ok_or("Invalid resource fixture URL")?,
        })
    }
}

struct Resources {
    center: Retained<ResourceCenter>,
    installations: [Installation; 2],
}

const IMAGE_SIZE: NSSize = NSSize::new(16.0, 16.0);

define_class!(
    // SAFETY: The fixture uses the NSWorkspace initializer and matches its selectors.
    #[unsafe(super(NSWorkspace))]
    #[name = "NAVDesktopApplicationsAcceptanceResourceWorkspace"]
    #[thread_kind = objc2::MainThreadOnly]
    #[ivars = Resources]
    struct ResourceWorkspace;

    impl ResourceWorkspace {
        #[unsafe(method_id(notificationCenter))]
        fn center(&self) -> Retained<NSNotificationCenter> {
            Retained::into_super(self.ivars().center.clone())
        }

        #[unsafe(method_id(URLForApplicationWithBundleIdentifier:))]
        fn lookup(&self, identifier: &NSString) -> Option<Retained<NSURL>> {
            self.ivars()
                .installations
                .iter()
                .find(|app| identifier == &*app.identifier)
                .map(|app| app.url.clone())
        }

        #[unsafe(method_id(iconForFile:))]
        fn icon(&self, _path: &NSString) -> Retained<NSImage> {
            NSImage::initWithSize(NSImage::alloc(), IMAGE_SIZE)
        }
    }
);

define_class!(
    // SAFETY: This uses NSRunningApplication's initializer and matches bundleIdentifier.
    #[unsafe(super(NSRunningApplication))]
    #[name = "NAVDesktopApplicationsAcceptanceResourceChangeApplication"]
    #[ivars = Retained<NSString>]
    struct ChangedApplication;

    impl ChangedApplication {
        #[unsafe(method_id(bundleIdentifier))]
        fn identifier(&self) -> Retained<NSString> {
            self.ivars().clone()
        }
    }
);

pub(super) fn run(fixture: &Fixture) -> AcceptanceResult {
    let prefix = format!(
        "com.naviapps.desktop-applications.resources.{}",
        std::process::id()
    );
    let first_id = format!("{prefix}.first");
    let second_id = format!("{prefix}.second");
    let first_name = "リソース";
    let installations = [
        Installation::create(&fixture.work, &first_id, first_name)?,
        Installation::create(&fixture.work, &second_id, "Other resource")?,
    ];
    let center = ResourceCenter::alloc().set_ivars(Mutex::default());
    // SAFETY: This initializes the allocated NotificationCenter subclass once.
    let center: Retained<ResourceCenter> = unsafe { msg_send![super(center), init] };
    let workspace = ResourceWorkspace::alloc(fixture.mtm).set_ivars(Resources {
        center: center.clone(),
        installations,
    });
    // SAFETY: This initializes the allocated NSWorkspace subclass once on the main thread.
    let workspace: Retained<ResourceWorkspace> = unsafe { msg_send![super(workspace), init] };
    let weak_workspace = Weak::from_retained(&workspace);
    let resources = ApplicationResources::new(fixture.mtm, &workspace);
    drop(workspace);
    require(
        weak_workspace.load().is_some(),
        "Resources did not retain the supplied workspace",
    )?;
    require(
        center.observer_count() == 2,
        "The supplied workspace did not register both resource observers",
    )?;
    require(
        resources.display_name(&format!(" {first_id}\n")).as_deref() == Some(first_name),
        "The supplied workspace did not resolve the fixture display name",
    )?;

    let icon = |id: &str| resources.icon(id).ok_or("Missing injected workspace icon");
    let initial = icon(&first_id)?;
    let unrelated = icon(&second_id)?;
    resources.invalidate(Some(&format!("{first_id}\0")));
    require(
        ptr::eq(&*initial, &*icon(&first_id)?),
        "An invalid identifier evicted the icon",
    )?;
    resources.invalidate(Some(&format!(" {first_id}\n")));
    let mut previous = icon(&first_id)?;
    require(
        !ptr::eq(&*initial, &*previous),
        "An explicit identifier invalidation kept the icon",
    )?;

    let application = ChangedApplication::alloc().set_ivars(NSString::from_str(&first_id));
    // SAFETY: This initializes the allocated NSRunningApplication subclass once.
    let application: Retained<ChangedApplication> = unsafe { msg_send![super(application), init] };
    // SAFETY: AppKit provides immutable names and the key for its running application payload.
    let (key, launched, terminated) = unsafe {
        (
            NSWorkspaceApplicationKey,
            NSWorkspaceDidLaunchApplicationNotification,
            NSWorkspaceDidTerminateApplicationNotification,
        )
    };
    let info = NSDictionary::<NSString, AnyObject>::from_slices(&[key], &[&application]);
    // SAFETY: The values are Objective-C objects and the NSString key is copyable.
    let info = unsafe { info.cast_unchecked::<AnyObject, AnyObject>() };
    for notification in [launched, terminated] {
        // SAFETY: The isolated center receives the same key and value types as NSWorkspace.
        unsafe { center.postNotificationName_object_userInfo(notification, None, Some(info)) };
        let refreshed = icon(&first_id)?;
        require(
            !ptr::eq(&*previous, &*refreshed),
            "A lifecycle notification kept the matching icon",
        )?;
        require(
            ptr::eq(&*unrelated, &*icon(&second_id)?),
            "A lifecycle notification evicted an unrelated icon",
        )?;
        previous = refreshed;
    }

    // SAFETY: This posts a nil sender on the isolated center to exercise an absent workspace payload.
    unsafe { center.postNotificationName_object(launched, None) };
    let refreshed = icon(&first_id)?;
    require(
        !ptr::eq(&*previous, &*refreshed) && !ptr::eq(&*unrelated, &*icon(&second_id)?),
        "A lifecycle notification without an identifier did not clear the cache",
    )?;
    resources.invalidate(None);
    let cleared = icon(&first_id)?;
    require(
        !ptr::eq(&*refreshed, &*cleared),
        "An explicit global invalidation kept the icon",
    )?;

    drop(resources);
    require(
        center.observer_count() == 0 && weak_workspace.load().is_none(),
        "Resource teardown did not remove its observers and release the workspace",
    )?;
    require(
        initial.size() == IMAGE_SIZE && cleared.size() == IMAGE_SIZE,
        "The caller's retained icons did not survive resource teardown",
    )?;
    println!("Injected macOS resources, scoped lifecycle invalidation and teardown passed.");
    Ok(())
}
