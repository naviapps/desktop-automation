//! AppKit application discovery, opening, identity, observation and control.

use crate::{ApplicationIdentifier, ApplicationSnapshot, IdentifierKind, ProcessIdentity};
use launch_plan::select_display_name;
pub use objc2::MainThreadMarker;
use objc2::rc::{Retained, autoreleasepool};
pub use objc2_app_kit::{
    NSApplicationActivationOptions, NSApplicationActivationPolicy, NSImage, NSRunningApplication,
    NSWorkspace, NSWorkspaceOpenConfiguration,
};
use objc2_foundation::{NSArray, NSRange, NSString};
pub use objc2_foundation::{NSNotificationCenter, NSURL};
use std::{mem::MaybeUninit, ptr::NonNull};

mod bundle_metadata;
mod control;
mod events;
mod instance;
mod launch_plan;
mod opening;
mod opening_request;
mod picker_labels;
mod resources;
mod running_changes;
#[cfg(test)]
mod tests;

pub use bundle_metadata::{SelectedBundleInfo, selected_bundle_at_url};
pub use control::{
    ApplicationControl, ControlError, activate_current_application, control_application,
};
pub use events::{EventSubscription, observe_application_events, observe_resource_changes};
pub use instance::RunningInstance;
pub use opening::{
    APPLICATION_DIRECTORIES, BundleError, OpeningError, OpeningSource, OpeningTarget,
    ResolvedOpening, installed_application_url_with_name, request_opening, resolve_opening,
};
pub use opening_request::OpeningRequest;
pub use picker_labels::picker_labels;
pub use resources::ApplicationResources;
pub use running_changes::RunningChanges;

/// Returns the current application's snapshot if it has a live process.
pub fn current_application() -> Option<ApplicationSnapshot> {
    live_snapshot(&native_current_application())
}

/// Returns a live application snapshot for the given positive process identifier.
pub fn running_application(pid: i32) -> Option<ApplicationSnapshot> {
    let application = native_running_application(pid)?;
    let value = live_snapshot(&application)?;
    (value.identity.process_id == u32::try_from(pid).ok()?).then_some(value)
}

/// Returns live application snapshots in the supplied workspace's order.
pub fn running_applications(
    workspace: &NSWorkspace,
    activation_policy: Option<NSApplicationActivationPolicy>,
) -> Vec<ApplicationSnapshot> {
    let mut applications = native_running_applications(workspace);
    if let Some(policy) = activation_policy {
        applications.retain(|application| application.activationPolicy() == policy);
    }
    applications
        .iter()
        .filter_map(|application| live_snapshot(application))
        .collect()
}

/// The recorded text needed to offer a running application for selection.
pub struct ApplicationLabel {
    /// The bundle identifier.
    pub bundle_identifier: String,
    /// The localized name.
    pub display_name: String,
}

/// Returns regular applications with both labels in workspace order.
pub fn application_labels(workspace: &NSWorkspace) -> Vec<ApplicationLabel> {
    regular_labels(&native_running_applications(workspace))
}

fn regular_labels(applications: &[Retained<NSRunningApplication>]) -> Vec<ApplicationLabel> {
    applications
        .iter()
        .filter_map(|application| {
            autoreleasepool(|_| {
                if application.activationPolicy() != NSApplicationActivationPolicy::Regular {
                    return None;
                }
                let identifier = application.bundleIdentifier()?;
                let name = application.localizedName()?;
                is_live(application).then(|| ApplicationLabel {
                    bundle_identifier: copy_string(&identifier),
                    display_name: copy_string(&name),
                })
            })
        })
        .collect()
}

/// Returns live application snapshots matching the normalized bundle identifier.
pub fn running_applications_with_bundle_identifier(
    bundle_identifier: &str,
) -> Vec<ApplicationSnapshot> {
    autoreleasepool(|_| {
        matching_running_applications(bundle_identifier, bundle_candidates)
            .filter_map(|application| live_snapshot(&application))
            .collect()
    })
}

/// Returns the first usable recorded name whose UTF-8 length fits the limit.
pub fn running_display_name_with_bundle_identifier(
    bundle_identifier: &str,
    maximum_bytes: usize,
) -> Option<String> {
    autoreleasepool(|_| {
        let applications = matching_running_applications(bundle_identifier, bundle_candidates);
        first_usable_running_display_name(
            applications.map(|application| recorded_display_name(&application)),
            maximum_bytes,
        )
    })
}

/// Returns a snapshot of the supplied workspace's live frontmost application.
pub fn frontmost_application(workspace: &NSWorkspace) -> Option<ApplicationSnapshot> {
    let application = native_frontmost_application(workspace)?;
    live_snapshot(&application)
}

/// Returns the live frontmost application's recorded bundle identifier.
pub fn frontmost_application_bundle_identifier(workspace: &NSWorkspace) -> Option<String> {
    autoreleasepool(|_| {
        let application = native_frontmost_application(workspace)?;
        if !is_live(&application) {
            return None;
        }
        application.bundleIdentifier().as_deref().map(copy_string)
    })
}

/// Returns the preferred registered installation from the supplied workspace.
pub fn installed_application_url(
    workspace: &NSWorkspace,
    bundle_identifier: &str,
) -> Option<Retained<NSURL>> {
    autoreleasepool(|_| {
        let identifier = normalized_bundle_identifier(bundle_identifier)?;
        workspace.URLForApplicationWithBundleIdentifier(&identifier)
    })
}

/// Returns registered installations in the supplied workspace's order.
pub fn installed_application_urls(
    workspace: &NSWorkspace,
    bundle_identifier: &str,
) -> Vec<Retained<NSURL>> {
    autoreleasepool(|_| {
        let Some(identifier) = normalized_bundle_identifier(bundle_identifier) else {
            return Vec::new();
        };
        workspace
            .URLsForApplicationsWithBundleIdentifier(&identifier)
            .to_vec()
    })
}

/// Retrieves the current AppKit application for callers that retain native identity.
pub fn native_current_application() -> Retained<NSRunningApplication> {
    autoreleasepool(|_| NSRunningApplication::currentApplication())
}

/// Retrieves AppKit's process lookup result for native identity revalidation.
pub fn native_running_application(pid: i32) -> Option<Retained<NSRunningApplication>> {
    if pid <= 0 {
        return None;
    }
    autoreleasepool(|_| NSRunningApplication::runningApplicationWithProcessIdentifier(pid))
}

/// Retrieves the supplied workspace's retained applications for native observation.
pub fn native_running_applications(workspace: &NSWorkspace) -> Vec<Retained<NSRunningApplication>> {
    autoreleasepool(|_| workspace.runningApplications().to_vec())
}

/// Retrieves the retained AppKit candidates for a normalized bundle identifier.
pub fn native_running_applications_with_bundle_identifier(
    bundle_identifier: &str,
) -> Vec<Retained<NSRunningApplication>> {
    autoreleasepool(|_| {
        let Some(identifier) = normalized_bundle_identifier(bundle_identifier) else {
            return Vec::new();
        };
        bundle_candidates(&identifier).to_vec()
    })
}

/// Retrieves the retained frontmost application from the supplied workspace.
pub fn native_frontmost_application(
    workspace: &NSWorkspace,
) -> Option<Retained<NSRunningApplication>> {
    autoreleasepool(|_| workspace.frontmostApplication())
}

/// Records the supplied retained application, including terminated instances.
pub fn snapshot(application: &NSRunningApplication) -> ApplicationSnapshot {
    autoreleasepool(|_| {
        let process_id = u32::try_from(application.processIdentifier()).unwrap_or(0);
        let identifier =
            application
                .bundleIdentifier()
                .as_deref()
                .map(|identifier| ApplicationIdentifier {
                    kind: IdentifierKind::Bundle,
                    value: copy_string(identifier),
                });
        let display_name = recorded_display_name(application);
        let terminated = application.isTerminated();
        ApplicationSnapshot {
            identity: ProcessIdentity {
                process_id,
                start_time: start_time(application),
            },
            identifier,
            display_name,
            terminated,
        }
    })
}

/// Returns when the application started, in microseconds since 1970. It is zero
/// if the application has quit and AppKit did not record its launch date.
pub fn start_time(application: &NSRunningApplication) -> u64 {
    autoreleasepool(|_| match application.launchDate() {
        Some(date) => launch_token(date.timeIntervalSince1970()),
        // Launch Services did not launch it. Finder is one example.
        None => process_start_time(application.processIdentifier()).unwrap_or(0),
    })
}

fn process_start_time(process_id: i32) -> Option<u64> {
    // `struct kinfo_proc`, which starts with the start time of the process.
    #[repr(C)]
    struct ProcessInfo {
        started: libc::timeval,
        rest: [u8; 632],
    }
    if process_id <= 0 {
        return None;
    }
    let mut name = [
        libc::CTL_KERN,
        libc::KERN_PROC,
        libc::KERN_PROC_PID,
        process_id,
    ];
    let mut info = MaybeUninit::<ProcessInfo>::uninit();
    let mut length = size_of::<ProcessInfo>();
    // SAFETY: The name and the output have the lengths that are passed.
    let status = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            name.len() as u32,
            info.as_mut_ptr().cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    // The kernel writes nothing if the process does not exist.
    if status != 0 || length != size_of::<ProcessInfo>() {
        return None;
    }
    // SAFETY: The kernel has written the whole structure.
    let started = unsafe { info.assume_init() }.started;
    let seconds = u64::try_from(started.tv_sec).ok()?;
    let microseconds = u64::try_from(started.tv_usec).ok()?;
    seconds.checked_mul(1_000_000)?.checked_add(microseconds)
}

fn launch_token(unix_seconds: f64) -> u64 {
    let microseconds = (unix_seconds * 1_000_000.0).round();
    if microseconds > 0.0 && microseconds < u64::MAX as f64 {
        microseconds as u64
    } else {
        0
    }
}

fn is_live(application: &NSRunningApplication) -> bool {
    application.processIdentifier() > 0 && !application.isTerminated()
}

fn live_snapshot(application: &NSRunningApplication) -> Option<ApplicationSnapshot> {
    if !is_live(application) {
        return None;
    }
    let value = snapshot(application);
    // AppKit can list a process that has quit. It then has no start time.
    (!value.terminated && value.identity.validate().is_ok()).then_some(value)
}

fn normalized_bundle_identifier(identifier: &str) -> Option<Retained<NSString>> {
    IdentifierKind::Bundle
        .normalized_value(identifier)
        .ok()
        .map(NSString::from_str)
}

fn bundle_candidates(identifier: &NSString) -> Retained<NSArray<NSRunningApplication>> {
    NSRunningApplication::runningApplicationsWithBundleIdentifier(identifier)
}

fn matching_running_applications<I: IntoIterator<Item = Retained<NSRunningApplication>>>(
    bundle_identifier: &str,
    lookup: impl FnOnce(&NSString) -> I,
) -> impl Iterator<Item = Retained<NSRunningApplication>> {
    normalized_bundle_identifier(bundle_identifier)
        .map(|identifier| {
            lookup(&identifier).into_iter().filter(move |application| {
                is_live(application)
                    && application
                        .bundleIdentifier()
                        .is_some_and(|actual| bundle_identifier_matches(&actual, &identifier))
            })
        })
        .into_iter()
        .flatten()
}

fn recorded_display_name(application: &NSRunningApplication) -> Option<String> {
    application.localizedName().as_deref().map(copy_string)
}

fn first_usable_running_display_name(
    names: impl Iterator<Item = Option<String>>,
    maximum_bytes: usize,
) -> Option<String> {
    select_display_name(names.map(|name| name.filter(|name| name.len() <= maximum_bytes)))
}

fn bundle_identifier_matches(actual: &NSString, expected: &NSString) -> bool {
    // Swift String equality uses canonical equivalence. Keep both recorded spellings intact.
    actual.isEqualToString(expected)
        || actual
            .precomposedStringWithCanonicalMapping()
            .isEqualToString(&expected.precomposedStringWithCanonicalMapping())
}

fn copy_string(value: &NSString) -> String {
    // Copy code units so embedded NULs survive and unpaired surrogates become U+FFFD.
    let mut units = vec![0; value.length()];
    if units.is_empty() {
        return String::new();
    }
    let range = NSRange::new(0, units.len());
    // SAFETY: The vector has writable storage for the whole range of this immutable string.
    unsafe { value.getCharacters_range(NonNull::from(&mut units[..]).cast(), range) };
    String::from_utf16_lossy(&units)
}
