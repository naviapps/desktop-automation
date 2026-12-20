use objc2::rc::{Retained, autoreleasepool};

use crate::{
    NSRunningApplication, NSWorkspace, copy_string, frontmost_running_application,
    running_application_for_process_identifier,
};

/// A retained instance of a running application with a known launch date.
pub struct RunningApplicationInstance {
    recorded: RecordedInstance<Retained<NSRunningApplication>>,
}

impl RunningApplicationInstance {
    /// Records a live application by PID. May run synchronously off the main thread.
    pub fn capture(process_identifier: i32) -> Option<Self> {
        autoreleasepool(|_| {
            let application = running_application_for_process_identifier(process_identifier)?;
            Self::from_application(process_identifier, application)
        })
    }

    /// Records the supplied workspace's frontmost application on the main thread.
    pub fn capture_frontmost(workspace: &NSWorkspace) -> Option<Self> {
        autoreleasepool(|_| {
            let application = frontmost_running_application(workspace)?;
            Self::from_application(application.processIdentifier(), application)
        })
    }

    /// Records the shared workspace's frontmost application on the main thread.
    pub fn capture_frontmost_shared() -> Option<Self> {
        autoreleasepool(|_| Self::capture_frontmost(&NSWorkspace::sharedWorkspace()))
    }

    /// Returns the process identifier read during capture.
    pub fn process_identifier(&self) -> i32 {
        self.recorded.process_identifier
    }

    /// Returns the bundle identifier read during capture, if present.
    pub fn bundle_identifier(&self) -> Option<&str> {
        self.recorded.bundle_identifier.as_deref()
    }

    /// Revalidates by PID. May run synchronously off the main thread.
    pub fn is_current(&self) -> bool {
        self.matches(|| running_application_for_process_identifier(self.process_identifier()))
    }

    /// Checks the supplied workspace's frontmost application on the main thread.
    pub fn is_current_frontmost(&self, workspace: &NSWorkspace) -> bool {
        self.matches(|| frontmost_running_application(workspace))
    }

    /// Checks the shared workspace's frontmost application on the main thread.
    pub fn is_current_frontmost_shared(&self) -> bool {
        self.matches(|| frontmost_running_application(&NSWorkspace::sharedWorkspace()))
    }

    /// Checks a fresh candidate if the retained application has not terminated.
    pub fn matches(&self, lookup: impl FnOnce() -> Option<Retained<NSRunningApplication>>) -> bool {
        autoreleasepool(|_| self.recorded.matches(lookup))
    }

    fn from_application(
        process_identifier: i32,
        application: Retained<NSRunningApplication>,
    ) -> Option<Self> {
        let recorded = RecordedInstance::capture(process_identifier, application)?;
        Some(Self { recorded })
    }
}

struct RecordedInstance<Application> {
    process_identifier: i32,
    bundle_identifier: Option<String>,
    application: Application,
    launch_date: f64,
}

impl<Application: ApplicationRecord> RecordedInstance<Application> {
    fn capture(process_identifier: i32, application: Application) -> Option<Self> {
        if process_identifier <= 0
            || application.process_identifier() != process_identifier
            || application.is_terminated()
        {
            return None;
        }
        let launch_date = application.launch_date()?;
        Some(Self {
            process_identifier,
            bundle_identifier: application.bundle_identifier(),
            application,
            launch_date,
        })
    }

    fn matches(&self, lookup: impl FnOnce() -> Option<Application>) -> bool {
        if self.application.is_terminated() {
            return false;
        }
        let Some(current) = lookup() else {
            return false;
        };
        !current.is_terminated()
            && current.process_identifier() == self.process_identifier
            && current.launch_date() == Some(self.launch_date)
    }
}

trait ApplicationRecord {
    fn process_identifier(&self) -> i32;
    fn bundle_identifier(&self) -> Option<String>;
    fn launch_date(&self) -> Option<f64>;
    fn is_terminated(&self) -> bool;
}

impl ApplicationRecord for Retained<NSRunningApplication> {
    fn process_identifier(&self) -> i32 {
        self.processIdentifier()
    }

    fn bundle_identifier(&self) -> Option<String> {
        self.bundleIdentifier().as_deref().map(copy_string)
    }

    fn launch_date(&self) -> Option<f64> {
        // Swift Date compares its unrounded interval from the reference date.
        self.launchDate()
            .map(|date| date.timeIntervalSinceReferenceDate())
    }

    fn is_terminated(&self) -> bool {
        self.isTerminated()
    }
}

#[cfg(test)]
mod tests;
