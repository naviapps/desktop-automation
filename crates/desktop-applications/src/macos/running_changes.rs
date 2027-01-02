use std::{
    collections::HashSet,
    ffi::{CString, c_void},
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::{NonNull, null_mut},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, ClassBuilder, Ivar, Sel};
use objc2::{ClassType, MainThreadMarker, Message, msg_send, sel};
use objc2_foundation::{
    NSKeyValueObservingOptions, NSObject, NSObjectNSKeyValueObserverRegistration, NSString,
    ns_string,
};

use crate::macos::{
    ApplicationLabel, NSRunningApplication, NSWorkspace, native_running_applications,
    regular_labels,
};

struct ObserverState {
    active: AtomicBool,
    invalidate: Box<dyn Fn() + Send + Sync>,
}

fn observer_class() -> (&'static AnyClass, &'static Ivar) {
    // Register the private class without define_class!'s exported linker symbols.
    static CLASS: OnceLock<(&AnyClass, &Ivar)> = OnceLock::new();
    *CLASS.get_or_init(|| {
        // Another copy of this crate in the process needs a class of its own.
        let name = CString::new(format!("NAVRunningChangesObserver{:p}", &CLASS))
            .expect("a class name without NUL");
        let mut class = ClassBuilder::new(&name, NSObject::class())
            .expect("unique running application observer class");
        class.add_ivar::<*mut c_void>(c"state");
        // SAFETY: These implementations match the inherited NSObject selectors.
        unsafe {
            class.add_method(
                sel!(observeValueForKeyPath:ofObject:change:context:),
                observe as extern "C-unwind" fn(_, _, _, _, _, _),
            );
            class.add_method(sel!(dealloc), dealloc as extern "C-unwind" fn(_, _));
        }
        let class = class.register();
        let state = class.instance_variable(c"state").expect("registered ivar");
        (class, state)
    })
}

// SAFETY: `observer` must be an instance of the private class.
unsafe fn state_slot(observer: &NSObject) -> *mut *mut c_void {
    let (_, ivar) = observer_class();
    // SAFETY: The ivar was registered on the class with this pointer type.
    unsafe { ivar.load_ptr(observer) }
}

extern "C-unwind" fn observe(
    observer: &NSObject,
    _selector: Sel,
    _key_path: Option<&NSString>,
    _object: Option<&AnyObject>,
    _change: Option<&AnyObject>,
    _context: *mut c_void,
) {
    // Cancellation may remove the observation while the callback runs.
    let observer = observer.retain();
    // SAFETY: This method belongs to the private class. The state pointer is
    // initialized before observation starts and is valid until deallocation.
    let state = unsafe { (*state_slot(&observer)).cast::<ObserverState>().as_ref() };
    if let Some(state) = state
        && state.active.load(Ordering::Acquire)
    {
        let _ = catch_unwind(AssertUnwindSafe(|| (state.invalidate)()));
    }
}

extern "C-unwind" fn dealloc(observer: NonNull<NSObject>, _selector: Sel) {
    // SAFETY: Only the private class invokes this method. The ivar is zeroed at
    // allocation and is either null or exclusively owns the Rust state here.
    let state = unsafe { state_slot(observer.as_ref()).replace(null_mut()) };
    if !state.is_null() {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Observer::new installed this Box exactly once.
            drop(unsafe { Box::from_raw(state.cast::<ObserverState>()) });
        }));
    }
    // SAFETY: Run NSObject's deallocator exactly once after releasing our state.
    unsafe { msg_send![super(observer, NSObject::class()), dealloc] }
}

struct Observer(Retained<NSObject>);

impl Observer {
    fn new(invalidate: impl Fn() + Send + Sync + 'static) -> Self {
        let (class, _) = observer_class();
        // SAFETY: This class inherits NSObject's supported +new initializer.
        let observer: Retained<NSObject> = unsafe { msg_send![class, new] };
        let state = Box::new(ObserverState {
            active: AtomicBool::new(true),
            invalidate: Box::new(invalidate),
        });
        // SAFETY: The ivar belongs to this object. No callbacks can reach it yet.
        unsafe { state_slot(&observer).write(Box::into_raw(state).cast()) };
        Self(observer)
    }

    fn deactivate(&self) {
        // SAFETY: Observer::new initialized the state and this receiver owns it.
        let state = unsafe { &*(*state_slot(&self.0)).cast::<ObserverState>() };
        state.active.store(false, Ordering::Release);
    }

    fn add(&self, object: &NSObject, key: &NSString) {
        // SAFETY: The caller retains both objects and pairs registration with
        // removal. The registered keys are KVO-compliant AppKit properties.
        unsafe {
            object.addObserver_forKeyPath_options_context(
                &self.0,
                key,
                NSKeyValueObservingOptions::empty(),
                null_mut(),
            );
        }
    }

    fn remove(&self, object: &NSObject, key: &NSString) {
        // SAFETY: This removes a matching registration while both objects live.
        unsafe { object.removeObserver_forKeyPath_context(&self.0, key, null_mut()) };
    }
}

/// Tracks workspace membership and the activation policy of each current app.
/// Dropping the subscription removes every observation on the main thread.
pub struct RunningChanges {
    observer: Observer,
    workspace: Retained<NSWorkspace>,
    applications: HashSet<Retained<NSRunningApplication>>,
    _main_thread: MainThreadMarker,
}

impl RunningChanges {
    /// Subscribes synchronously. There is no initial invalidation. The callback
    /// may run on any thread and should only signal the host to reconcile later.
    pub fn observe(
        workspace: &NSWorkspace,
        invalidate: impl Fn() + Send + Sync + 'static,
        main_thread: MainThreadMarker,
    ) -> Self {
        let workspace = workspace.retain();
        let observer = Observer::new(invalidate);
        observer.add(&workspace, ns_string!("runningApplications"));
        let mut changes = Self {
            observer,
            workspace,
            applications: HashSet::new(),
            _main_thread: main_thread,
        };
        changes.reconcile();
        changes
    }

    /// Reconciles policy observations against the latest workspace membership.
    /// Call after receiving an invalidation and before refreshing a snapshot.
    pub fn reconcile(&mut self) {
        self.reconcile_workspace();
    }

    /// Reconciles membership and returns regular labels from the same workspace list.
    pub fn application_labels(&mut self) -> Vec<ApplicationLabel> {
        regular_labels(&self.reconcile_workspace())
    }

    fn reconcile_workspace(&mut self) -> Vec<Retained<NSRunningApplication>> {
        let applications = native_running_applications(&self.workspace);
        let current: HashSet<_> = applications.iter().collect();
        let policy = ns_string!("activationPolicy");
        // Retained NSRunningApplication equality and hashing use NSObject
        // semantics, so an equal new reference preserves the existing observation.
        self.applications.retain(|application| {
            if current.contains(application) {
                return true;
            }
            self.observer.remove(application, policy);
            false
        });
        for application in current {
            if self.applications.insert(application.clone()) {
                self.observer.add(application, policy);
            }
        }
        applications
    }
}

impl Drop for RunningChanges {
    fn drop(&mut self) {
        self.observer.deactivate();
        self.observer
            .remove(&self.workspace, ns_string!("runningApplications"));
        for application in &self.applications {
            self.observer
                .remove(application, ns_string!("activationPolicy"));
        }
    }
}
