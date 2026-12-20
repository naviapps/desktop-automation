use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::NonNull,
    sync::{Arc, Mutex, PoisonError},
};

use block2::RcBlock;
use desktop_applications::{ApplicationEvent, Lifecycle};
use objc2::{
    MainThreadMarker, Message,
    rc::{Retained, autoreleasepool},
    runtime::ProtocolObject,
};
use objc2_app_kit::{
    NSRunningApplication, NSWorkspace, NSWorkspaceApplicationKey,
    NSWorkspaceDidActivateApplicationNotification, NSWorkspaceDidDeactivateApplicationNotification,
    NSWorkspaceDidLaunchApplicationNotification, NSWorkspaceDidTerminateApplicationNotification,
};
use objc2_foundation::{
    NSCurrentLocaleDidChangeNotification, NSNotification, NSNotificationCenter, NSNotificationName,
    NSObjectProtocol, NSOperationQueue,
};

use crate::{copy_string, snapshot};

type NotificationVisitor = dyn Fn(NotificationKind, &NSNotification) + Send + Sync;

#[derive(Clone, Copy)]
enum NotificationKind {
    Workspace(Lifecycle),
    Locale,
}

/// Observes selected events on the main queue until dropped.
pub struct ApplicationEventSubscription {
    registrations: Vec<NotificationRegistration>,
    visitor: Arc<Mutex<Option<Arc<NotificationVisitor>>>>,
}

struct NotificationRegistration {
    center: Retained<NSNotificationCenter>,
    token: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

// SAFETY: NotificationCenter returns these opaque Foundation tokens for
// removal through its thread-safe API. We use the tokens only for removal and
// reference counting. The captured visitor can be called and dropped safely.
unsafe impl Send for ApplicationEventSubscription {}

impl ApplicationEventSubscription {
    fn new(visit: impl Fn(NotificationKind, &NSNotification) + Send + Sync + 'static) -> Self {
        Self {
            registrations: Vec::new(),
            visitor: Arc::new(Mutex::new(Some(Arc::new(visit)))),
        }
    }

    fn register(&mut self, center: &NSNotificationCenter, kind: NotificationKind) {
        let visitor = Arc::clone(&self.visitor);
        let block = RcBlock::new(move |notification: NonNull<NSNotification>| {
            // A copied Foundation block may run after removal. Taking an
            // owned visitor under the lock keeps it alive through delivery.
            let visit = visitor
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            if let Some(visit) = visit {
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    // SAFETY: Foundation borrows the notification for this call.
                    visit(kind, unsafe { notification.as_ref() });
                }));
            }
        });
        // SAFETY: The block's captures are Send and Sync. Foundation can
        // copy it for delivery on the main operation queue.
        let token = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(notification_name(kind)),
                None,
                Some(&NSOperationQueue::mainQueue()),
                &block,
            )
        };
        self.registrations.push(NotificationRegistration {
            center: center.retain(),
            token,
        });
    }
}

impl Drop for ApplicationEventSubscription {
    fn drop(&mut self) {
        let visitor = self
            .visitor
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        autoreleasepool(|_| {
            for registration in self.registrations.drain(..) {
                // SAFETY: Each registration came from this center.
                unsafe {
                    registration
                        .center
                        .removeObserver(registration.token.as_ref())
                };
            }
        });
        drop(visitor);
    }
}

/// Registers each requested lifecycle on the supplied workspace before returning.
///
/// The visitor receives owned snapshots on the main operation queue. Dropping
/// the subscription detaches all observers. An in-flight visitor can finish
/// after the subscription is dropped.
pub fn observe_application_events(
    _main_thread: MainThreadMarker,
    workspace: &NSWorkspace,
    lifecycles: &[Lifecycle],
    visit: impl Fn(ApplicationEvent) + Send + Sync + 'static,
) -> Option<ApplicationEventSubscription> {
    if lifecycles.is_empty() {
        return None;
    }
    autoreleasepool(|_| {
        let mut subscription = ApplicationEventSubscription::new(move |kind, notification| {
            if let NotificationKind::Workspace(lifecycle) = kind
                && let Some(application) = event_application(notification)
            {
                visit(ApplicationEvent {
                    lifecycle,
                    application: snapshot(&application),
                });
            }
        });
        let center = workspace.notificationCenter();
        for &lifecycle in lifecycles {
            subscription.register(&center, NotificationKind::Workspace(lifecycle));
        }
        Some(subscription)
    })
}

/// Observes launch, termination, and current-locale changes on the main queue.
/// A workspace event provides the recorded bundle identifier when available.
/// Locale changes and workspace events without an identifier deliver `None`.
pub fn observe_resource_changes(
    _main_thread: MainThreadMarker,
    workspace_center: Option<&NSNotificationCenter>,
    locale_center: Option<&NSNotificationCenter>,
    visit: impl Fn(Option<String>) + Send + Sync + 'static,
) -> Option<ApplicationEventSubscription> {
    if workspace_center.is_none() && locale_center.is_none() {
        return None;
    }
    autoreleasepool(|_| {
        let mut subscription = ApplicationEventSubscription::new(move |kind, notification| {
            let identifier = match kind {
                NotificationKind::Workspace(_) => event_application(notification)
                    .and_then(|application| application.bundleIdentifier())
                    .as_deref()
                    .map(copy_string),
                NotificationKind::Locale => None,
            };
            visit(identifier);
        });
        if let Some(center) = workspace_center {
            subscription.register(center, NotificationKind::Workspace(Lifecycle::Launched));
            subscription.register(center, NotificationKind::Workspace(Lifecycle::Terminated));
        }
        if let Some(center) = locale_center {
            subscription.register(center, NotificationKind::Locale);
        }
        Some(subscription)
    })
}

fn event_application(notification: &NSNotification) -> Option<Retained<NSRunningApplication>> {
    // SAFETY: AppKit provides the process-wide immutable key.
    let key = unsafe { NSWorkspaceApplicationKey };
    notification
        .userInfo()?
        .objectForKey(key)?
        .downcast::<NSRunningApplication>()
        .ok()
}

fn notification_name(kind: NotificationKind) -> &'static NSNotificationName {
    // SAFETY: AppKit and Foundation provide immutable, process-wide notification names.
    unsafe {
        match kind {
            NotificationKind::Workspace(Lifecycle::Launched) => {
                NSWorkspaceDidLaunchApplicationNotification
            }
            NotificationKind::Workspace(Lifecycle::Terminated) => {
                NSWorkspaceDidTerminateApplicationNotification
            }
            NotificationKind::Workspace(Lifecycle::Activated) => {
                NSWorkspaceDidActivateApplicationNotification
            }
            NotificationKind::Workspace(Lifecycle::Deactivated) => {
                NSWorkspaceDidDeactivateApplicationNotification
            }
            NotificationKind::Locale => NSCurrentLocaleDidChangeNotification,
        }
    }
}
