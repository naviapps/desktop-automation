#[cfg(target_os = "macos")]
fn main() {
    macos::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        cell::RefCell,
        sync::{
            Arc, Mutex,
            atomic::{AtomicIsize, Ordering},
        },
        thread,
    };

    use desktop_applications_macos::{
        NSApplicationActivationPolicy as Policy, NSRunningApplication, NSWorkspace,
        RunningApplicationChanges,
    };
    use objc2::rc::{Retained, Weak, autoreleasepool};
    use objc2::{AnyThread, DefinedClass, MainThreadMarker, define_class, msg_send};
    use objc2_foundation::{NSArray, NSObjectNSKeyValueObserverNotification, NSString, ns_string};

    const IDENTIFIER: &str = "com.example.fixture";

    pub(super) fn run() {
        // The subscription and its cancellation require the process main thread.
        let main_thread = MainThreadMarker::new().unwrap();
        autoreleasepool(|_| membership_and_policy_changes(main_thread));
        autoreleasepool(|_| cancellation_releases_the_workspace(main_thread));
    }

    fn membership_and_policy_changes(main_thread: MainThreadMarker) {
        let workspace = Workspace::new();
        let application = Application::new("Fixture 日本語");
        let threads = Arc::new(Mutex::new(Vec::new()));
        let callback_threads = Arc::clone(&threads);
        let mut changes = RunningApplicationChanges::observe(
            &workspace,
            move || {
                callback_threads
                    .lock()
                    .unwrap()
                    .push(MainThreadMarker::new().is_some());
            },
            main_thread,
        );
        assert!(threads.lock().unwrap().is_empty());

        workspace.set_running_applications(&[&application]);
        assert_eq!(*threads.lock().unwrap(), [true]);
        assert!(changes.regular_application_labels().is_empty());

        thread::scope(|scope| {
            scope.spawn(|| autoreleasepool(|_| application.set_policy(Policy::Regular)));
        });
        assert_eq!(*threads.lock().unwrap(), [true, false]);
        assert_labels(&mut changes, &[(IDENTIFIER, "Fixture 日本語")]);

        application.set_policy(Policy::Accessory);
        assert_eq!(*threads.lock().unwrap(), [true, false, true]);
        assert!(changes.regular_application_labels().is_empty());

        workspace.set_running_applications(&[]);
        assert_eq!(*threads.lock().unwrap(), [true, false, true, true]);
        changes.reconcile();
        assert!(changes.regular_application_labels().is_empty());
        application.set_policy(Policy::Regular);
        assert_eq!(*threads.lock().unwrap(), [true, false, true, true]);

        drop(changes);
        workspace.set_running_applications(&[&application]);
        assert_eq!(*threads.lock().unwrap(), [true, false, true, true]);
    }

    fn cancellation_releases_the_workspace(main_thread: MainThreadMarker) {
        let workspace = Workspace::new();
        let application = Application::new("");
        workspace.set_running_applications(&[&application]);
        let observed_workspace = Weak::from_retained(&workspace);
        let callbacks = Arc::new(Mutex::new(0));
        let count = Arc::clone(&callbacks);
        let mut changes = RunningApplicationChanges::observe(
            &workspace,
            move || *count.lock().unwrap() += 1,
            main_thread,
        );
        assert_eq!(*callbacks.lock().unwrap(), 0);

        drop(workspace);
        assert!(observed_workspace.load().is_some());
        application.set_policy(Policy::Regular);
        assert_eq!(*callbacks.lock().unwrap(), 1);
        assert_labels(&mut changes, &[(IDENTIFIER, "")]);

        drop(changes);
        application.set_policy(Policy::Accessory);
        assert_eq!(*callbacks.lock().unwrap(), 1);
        assert!(observed_workspace.load().is_none());
    }

    fn assert_labels(changes: &mut RunningApplicationChanges, expected: &[(&str, &str)]) {
        let labels = changes.regular_application_labels();
        let values: Vec<_> = labels
            .iter()
            .map(|label| {
                (
                    label.bundle_identifier.as_str(),
                    label.display_name.as_str(),
                )
            })
            .collect();
        assert_eq!(values, expected);
    }

    define_class!(
        // SAFETY: The fixture uses the superclass initializer and matches the inherited selector.
        #[unsafe(super(NSWorkspace))]
        #[name = "NAVDesktopApplicationsRunningChangesWorkspaceFixture"]
        #[ivars = RefCell<Retained<NSArray<NSRunningApplication>>>]
        struct Workspace;

        impl Workspace {
            #[unsafe(method_id(runningApplications))]
            fn running_applications(&self) -> Retained<NSArray<NSRunningApplication>> {
                self.ivars().borrow().clone()
            }
        }
    );

    impl Workspace {
        fn new() -> Retained<Self> {
            let workspace = Self::alloc().set_ivars(RefCell::new(NSArray::new()));
            // SAFETY: This calls the superclass initializer on the allocated fixture.
            unsafe { msg_send![super(workspace), init] }
        }

        fn set_running_applications(&self, applications: &[&NSRunningApplication]) {
            let key = ns_string!("runningApplications");
            self.willChangeValueForKey(key);
            self.ivars().replace(NSArray::from_slice(applications));
            self.didChangeValueForKey(key);
        }
    }

    struct ApplicationData {
        policy: AtomicIsize,
        name: &'static str,
    }

    define_class!(
        // SAFETY: The fixture uses the superclass initializer and matches the inherited selectors.
        #[unsafe(super(NSRunningApplication))]
        #[name = "NAVDesktopApplicationsRunningChangesApplicationFixture"]
        #[ivars = ApplicationData]
        struct Application;

        impl Application {
            #[unsafe(method(processIdentifier))]
            fn process_identifier(&self) -> i32 {
                707
            }

            #[unsafe(method(activationPolicy))]
            fn activation_policy(&self) -> Policy {
                Policy(self.ivars().policy.load(Ordering::Relaxed))
            }

            #[unsafe(method(isTerminated))]
            fn is_terminated(&self) -> bool {
                false
            }

            #[unsafe(method_id(bundleIdentifier))]
            fn bundle_identifier(&self) -> Retained<NSString> {
                NSString::from_str(IDENTIFIER)
            }

            #[unsafe(method_id(localizedName))]
            fn localized_name(&self) -> Retained<NSString> {
                NSString::from_str(self.ivars().name)
            }
        }
    );

    impl Application {
        fn new(name: &'static str) -> Retained<Self> {
            let application = Self::alloc().set_ivars(ApplicationData {
                policy: AtomicIsize::new(Policy::Accessory.0),
                name,
            });
            // SAFETY: This calls the superclass initializer on the allocated fixture.
            unsafe { msg_send![super(application), init] }
        }

        fn set_policy(&self, policy: Policy) {
            let key = ns_string!("activationPolicy");
            self.willChangeValueForKey(key);
            self.ivars().policy.store(policy.0, Ordering::Relaxed);
            self.didChangeValueForKey(key);
        }
    }
}
