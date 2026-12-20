use std::{
    ffi::c_void,
    fs,
    path::Path,
    ptr::null_mut,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use desktop_applications_macos::{
    NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace, RunningApplicationChanges,
    regular_application_labels,
};
use desktop_applications_macos_acceptance::TargetReceipt;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2::{AnyThread, DefinedClass, Message, define_class, msg_send};
use objc2_foundation::{
    NSDictionary, NSKeyValueChangeKey, NSKeyValueObservingOptions, NSObject,
    NSObjectNSKeyValueObserverRegistration, NSString, ns_string,
};

use super::{AcceptanceResult, Fixture, require, run_loop_for, wait, wait_for};

define_class!(
    // SAFETY: The subclass inherits NSObject's initializer and matches the KVO selector.
    #[unsafe(super(NSObject))]
    #[name = "NAVDesktopApplicationsAcceptanceMembershipObserver"]
    #[ivars = AtomicBool]
    struct MembershipObserver;

    impl MembershipObserver {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe(
            &self,
            _key_path: Option<&NSString>,
            _object: Option<&AnyObject>,
            _change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
            _context: *mut c_void,
        ) {
            let observer = self.retain();
            observer.ivars().store(true, Ordering::Release);
        }
    }
);

struct MembershipObservation<'a> {
    workspace: &'a NSWorkspace,
    observer: Retained<MembershipObserver>,
}

impl<'a> MembershipObservation<'a> {
    fn observe(workspace: &'a NSWorkspace) -> Self {
        let observer = MembershipObserver::alloc().set_ivars(AtomicBool::new(false));
        // SAFETY: NSObject's initializer accepts this allocated subclass.
        let observer: Retained<MembershipObserver> = unsafe { msg_send![super(observer), init] };
        // SAFETY: NSWorkspace documents this KVO key. Drop pairs registration with removal.
        unsafe {
            workspace.addObserver_forKeyPath_options_context(
                &observer,
                ns_string!("runningApplications"),
                NSKeyValueObservingOptions::empty(),
                null_mut(),
            );
        }
        Self {
            workspace,
            observer,
        }
    }

    fn require_stable(&self) -> AcceptanceResult {
        require(
            !self.observer.ivars().load(Ordering::Acquire),
            "Workspace membership notified during the isolated policy probe",
        )
    }
}

impl Drop for MembershipObservation<'_> {
    fn drop(&mut self) {
        // SAFETY: Both objects are alive and this removes the original registration.
        unsafe {
            self.workspace.removeObserver_forKeyPath_context(
                &self.observer,
                ns_string!("runningApplications"),
                null_mut(),
            );
        }
    }
}

fn owned_policy(
    workspace: &NSWorkspace,
    identifier: &NSString,
    owned: &NSRunningApplication,
) -> Option<NSApplicationActivationPolicy> {
    autoreleasepool(|_| {
        let mut matches =
            workspace
                .runningApplications()
                .to_vec()
                .into_iter()
                .filter(|application| {
                    application
                        .bundleIdentifier()
                        .is_some_and(|value| value.isEqualToString(identifier))
                });
        let application = matches.next()?;
        if matches.next().is_some()
            || &*application != owned
            || application.processIdentifier() != owned.processIdentifier()
            || application.isTerminated()
        {
            return None;
        }
        Some(application.activationPolicy())
    })
}

pub(super) fn accept_running_application_changes(
    fixture: &Fixture,
    owned: &NSRunningApplication,
    command: &Path,
    receipt: &Path,
) -> AcceptanceResult {
    let workspace = &fixture.workspace;
    let pid = owned.processIdentifier();
    let identifier = NSString::from_str(&fixture.bundle_identifier);
    let native_policy = || owned_policy(workspace, &identifier, owned);
    let regular = NSApplicationActivationPolicy::Regular;
    let accessory = NSApplicationActivationPolicy::Accessory;
    let timeout = Duration::from_secs(5);

    require(
        TargetReceipt::read(receipt)
            .is_some_and(|value| value.process_id == pid && value.activation_policy == regular.0),
        "Expected a regular Target baseline receipt for the owned PID",
    )?;
    wait(timeout, "AppKit did not see the regular Target", || {
        native_policy() == Some(regular)
    })?;
    require(
        regular_application_labels(workspace)
            .iter()
            .any(|label| label.bundle_identifier == fixture.bundle_identifier),
        "The native label query did not list the regular Target before subscribing",
    )?;

    let membership = MembershipObservation::observe(workspace);
    let invalidation_count = Arc::new(AtomicUsize::new(0));
    let signal = Arc::clone(&invalidation_count);
    let mut changes = RunningApplicationChanges::observe(
        workspace,
        move || {
            signal.fetch_add(1, Ordering::Release);
        },
        fixture.mtm,
    );
    let mut is_listed = || {
        changes
            .regular_application_labels()
            .iter()
            .any(|label| label.bundle_identifier == fixture.bundle_identifier)
    };
    require(
        is_listed(),
        "The subscribed workspace did not list the regular Target",
    )?;

    // No owned launch or termination may be in flight when the probe begins.
    run_loop_for(Duration::from_millis(500));
    membership.require_stable()?;
    require(
        invalidation_count.load(Ordering::Acquire) == 0,
        "Received a running-app invalidation before requesting a policy change",
    )?;

    let pending_command = command.with_extension("pending");
    for (policy, name) in [(accessory, "accessory"), (regular, "regular")] {
        let mut last_observed = invalidation_count.load(Ordering::Acquire);
        fs::write(&pending_command, policy.0.to_string())?;
        fs::rename(&pending_command, command)?;

        let mut observe_policy = || {
            let count = invalidation_count.load(Ordering::Acquire);
            if count == last_observed {
                return false;
            }
            last_observed = count;
            let current = native_policy();
            let listed = is_listed();
            current == Some(policy) && listed == (policy == regular)
        };
        let mut observed = false;
        let acknowledged = wait_for(
            timeout,
            &format!("Target did not acknowledge policy {name}"),
            || {
                observed |= observe_policy();
                TargetReceipt::read(receipt).filter(|value| value.requested_policy == policy.0)
            },
        )?;
        require(
            acknowledged.process_id == pid && acknowledged.policy_request_accepted,
            format!("The owned PID did not accept policy {name}"),
        )?;
        wait(
            timeout,
            &format!("No invalidation reflected the same PID at policy {name}"),
            || observed || observe_policy(),
        )?;
        membership.require_stable()?;
    }
    println!("Native macOS running application invalidation on same-PID policy changes passed.");
    Ok(())
}
