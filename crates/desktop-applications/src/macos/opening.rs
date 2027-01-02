use std::{
    collections::HashSet,
    fmt,
    panic::{AssertUnwindSafe, catch_unwind},
};

use crate::ApplicationSnapshot;
use block2::RcBlock;
use objc2::{
    MainThreadMarker, Message,
    rc::{Retained, autoreleasepool},
    runtime::Bool,
};
use objc2_app_kit::{NSRunningApplication, NSWorkspace, NSWorkspaceOpenConfiguration};
use objc2_foundation::{NSError, NSFileManager, NSString, NSURL};

use crate::macos::{
    bundle_metadata,
    bundle_metadata::has_application_extension,
    copy_string,
    launch_plan::{LaunchLookup, LaunchTargetKind, plan_launch},
    normalized_bundle_identifier, snapshot,
};

/// Conventional macOS application search locations, in lookup order.
pub const APPLICATION_DIRECTORIES: &[&str] = &[
    "/Applications",
    "/Applications/Utilities",
    "/System/Applications",
    "/System/Applications/Utilities",
    "/System/Library/CoreServices",
    "~/Applications",
];

/// The native inputs for resolving an application opening request.
pub enum OpeningTarget<'a> {
    /// An application at a known location.
    Bundle {
        /// The location of the bundle.
        url: &'a NSURL,
        /// The bundle identifier it must have.
        expected_identifier: Option<&'a str>,
        /// How AppKit should open it.
        configuration: &'a NSWorkspaceOpenConfiguration,
    },
    /// The registered application with a bundle identifier.
    Registered {
        /// The bundle identifier.
        identifier: &'a str,
        /// How AppKit should open it.
        configuration: &'a NSWorkspaceOpenConfiguration,
    },
    /// A name, path or bundle identifier from the user.
    Launch {
        /// The text to resolve.
        target: &'a str,
        /// Where to look for an application by name.
        search_directories: &'a [&'a str],
    },
}

/// Identifies the lookup used to resolve an application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpeningSource {
    /// A known location.
    Bundle,
    /// A registered bundle identifier.
    Registered,
    /// A path.
    ExplicitPath,
    /// A name in the search directories.
    Named,
}

/// Why a bundle could not be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BundleError {
    /// The location has no application that can be opened, or another one.
    InvalidBundle,
    /// The bundle identifier is empty or contains control characters.
    InvalidIdentifier,
    /// No installed application has the bundle identifier.
    NotRegistered,
    /// Nothing exists at the location.
    NotFound,
}

impl BundleError {
    fn permits_another_registration(self) -> bool {
        matches!(self, Self::InvalidBundle | Self::NotFound)
    }

    fn permits_lookup_by_name(self) -> bool {
        matches!(self, Self::InvalidIdentifier | Self::NotRegistered)
    }
}

impl fmt::Display for BundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidBundle => "not an application that can be opened",
            Self::InvalidIdentifier => "invalid bundle identifier",
            Self::NotRegistered => "no installed application has the bundle identifier",
            Self::NotFound => "bundle not found",
        })
    }
}

impl std::error::Error for BundleError {}

/// Why an application could not be opened.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OpeningError {
    /// The request was cancelled.
    Cancelled,
    /// No lookup found an application.
    Unresolved,
    /// The path is invalid.
    InvalidPath,
    /// Nothing exists at the path.
    PathNotFound,
    /// The application at the known location could not be used.
    Bundle(BundleError),
    /// The registered application could not be used.
    Registered(BundleError),
    /// The application at the path could not be used.
    ExplicitPath(BundleError),
    /// The application found by name could not be used.
    Named(BundleError),
    /// AppKit did not open the application.
    Rejected {
        /// The domain of the `NSError`.
        domain: String,
        /// The code of the `NSError`.
        code: isize,
        /// The localized description of the `NSError`.
        description: String,
    },
}

impl fmt::Display for OpeningError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("Application opening was cancelled"),
            Self::Unresolved => f.write_str("Could not resolve an application to open"),
            Self::InvalidPath => f.write_str("Invalid application path"),
            Self::PathNotFound => f.write_str("Application path not found"),
            Self::Bundle(reason) => write!(f, "Application bundle lookup failed ({reason})"),
            Self::Registered(reason) => {
                write!(f, "Registered application lookup failed ({reason})")
            }
            Self::ExplicitPath(reason) => {
                write!(f, "Application path lookup failed ({reason})")
            }
            Self::Named(reason) => write!(f, "Named application lookup failed ({reason})"),
            Self::Rejected {
                domain,
                code,
                description,
            } => write!(
                f,
                "The application was not opened: {description} ({domain} {code})"
            ),
        }
    }
}

impl std::error::Error for OpeningError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Bundle(reason)
            | Self::Registered(reason)
            | Self::ExplicitPath(reason)
            | Self::Named(reason) => Some(reason),
            _ => None,
        }
    }
}

/// The validated URL and retained configuration to pass to AppKit.
#[derive(Debug)]
pub struct ResolvedOpening {
    url: Retained<NSURL>,
    configuration: Retained<NSWorkspaceOpenConfiguration>,
    source: OpeningSource,
}

impl ResolvedOpening {
    /// The location of the application.
    pub fn url(&self) -> &NSURL {
        &self.url
    }

    /// How AppKit should open it.
    pub fn configuration(&self) -> &NSWorkspaceOpenConfiguration {
        &self.configuration
    }

    /// The lookup that found it.
    pub fn source(&self) -> OpeningSource {
        self.source
    }
}

/// Resolves and validates one application against the supplied workspace.
/// Cancellation is checked around native lookup and validation.
pub fn resolve_opening(
    _main_thread: MainThreadMarker,
    workspace: &NSWorkspace,
    target: OpeningTarget<'_>,
    is_cancelled: impl Fn() -> bool,
) -> Result<ResolvedOpening, OpeningError> {
    autoreleasepool(|_| {
        OpeningResolver {
            preferred: &|identifier| workspace.URLForApplicationWithBundleIdentifier(identifier),
            registrations: &|identifier| {
                workspace
                    .URLsForApplicationsWithBundleIdentifier(identifier)
                    .to_vec()
            },
            path_is_directory: &path_is_directory,
            can_open_bundle: &bundle_metadata::can_open_url,
            is_cancelled: &is_cancelled,
        }
        .resolve(target)
    })
}

/// Submits a configured AppKit request using the supplied workspace, URL and configuration.
/// AppKit owns the asynchronous block and may invoke it on a concurrent queue.
/// The result is the application that AppKit opened, or [`OpeningError::Rejected`].
pub fn request_opening(
    _main_thread: MainThreadMarker,
    workspace: &NSWorkspace,
    url: &NSURL,
    configuration: &NSWorkspaceOpenConfiguration,
    completion: impl Fn(Result<ApplicationSnapshot, OpeningError>) + Send + Sync + 'static,
) {
    autoreleasepool(|_| {
        let completion = RcBlock::new(
            move |application: *mut NSRunningApplication, error: *mut NSError| {
                // SAFETY: AppKit passes valid objects or null for the duration of the call.
                let result = unsafe { opening_result(application.as_ref(), error.as_ref()) };
                let _ = catch_unwind(AssertUnwindSafe(|| completion(result)));
            },
        );
        workspace.openApplicationAtURL_configuration_completionHandler(
            url,
            configuration,
            Some(&completion),
        );
    });
}

fn opening_result(
    application: Option<&NSRunningApplication>,
    error: Option<&NSError>,
) -> Result<ApplicationSnapshot, OpeningError> {
    match (application, error) {
        (Some(application), None) => Ok(snapshot(application)),
        (_, Some(error)) => Err(OpeningError::Rejected {
            domain: copy_string(&error.domain()),
            code: error.code(),
            description: copy_string(&error.localizedDescription()),
        }),
        (None, None) => Err(OpeningError::Rejected {
            domain: String::new(),
            code: 0,
            description: "AppKit returned no application".into(),
        }),
    }
}

/// Finds the first directory matching a name in the supplied search paths.
pub fn installed_application_url_with_name(
    name: &str,
    search_directories: &[&str],
) -> Option<Retained<NSURL>> {
    autoreleasepool(|_| {
        let name = plan_launch(name).bundle_file_name?;
        installed_name_url(&name, search_directories, &path_is_directory)
    })
}

struct OpeningResolver<'a> {
    preferred: &'a dyn Fn(&NSString) -> Option<Retained<NSURL>>,
    registrations: &'a dyn Fn(&NSString) -> Vec<Retained<NSURL>>,
    path_is_directory: &'a dyn Fn(&NSURL) -> Option<bool>,
    can_open_bundle: &'a dyn Fn(&NSURL, Option<&NSString>) -> bool,
    is_cancelled: &'a dyn Fn() -> bool,
}

impl OpeningResolver<'_> {
    fn resolve(&self, target: OpeningTarget<'_>) -> Result<ResolvedOpening, OpeningError> {
        self.check_cancelled()?;
        let (url, configuration, source) = match target {
            OpeningTarget::Bundle {
                url,
                expected_identifier,
                configuration,
            } => {
                let expected = expected_identifier.map(NSString::from_str);
                self.validate_bundle(url, expected.as_deref())?;
                (url.retain(), configuration.retain(), OpeningSource::Bundle)
            }
            OpeningTarget::Registered {
                identifier,
                configuration,
            } => (
                self.resolve_registered(identifier)?,
                configuration.retain(),
                OpeningSource::Registered,
            ),
            OpeningTarget::Launch {
                target,
                search_directories,
            } => {
                let (url, source) = self.resolve_launch(target, search_directories)?;
                let configuration = NSWorkspaceOpenConfiguration::configuration();
                configuration.setActivates(true);
                configuration
                    .setAllowsRunningApplicationSubstitution(source != OpeningSource::ExplicitPath);
                (url, configuration, source)
            }
        };
        Ok(ResolvedOpening {
            url,
            configuration,
            source,
        })
    }

    fn check_cancelled(&self) -> Result<(), OpeningError> {
        if (self.is_cancelled)() {
            Err(OpeningError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn validate_bundle(
        &self,
        url: &NSURL,
        expected: Option<&NSString>,
    ) -> Result<(), OpeningError> {
        if !url.isFileURL() || !has_application_extension(url) {
            return Err(OpeningError::Bundle(BundleError::InvalidBundle));
        }
        let is_directory = (self.path_is_directory)(url);
        self.check_cancelled()?;
        match is_directory {
            Some(true) => self.validate_contents(url, expected, OpeningError::Bundle),
            Some(false) => Err(OpeningError::Bundle(BundleError::InvalidBundle)),
            None => Err(OpeningError::Bundle(BundleError::NotFound)),
        }
    }

    fn validate_contents(
        &self,
        url: &NSURL,
        expected: Option<&NSString>,
        failure: impl FnOnce(BundleError) -> OpeningError,
    ) -> Result<(), OpeningError> {
        let can_open = (self.can_open_bundle)(url, expected);
        self.check_cancelled()?;
        if can_open {
            Ok(())
        } else {
            Err(failure(BundleError::InvalidBundle))
        }
    }

    fn resolve_registered(&self, identifier: &str) -> Result<Retained<NSURL>, OpeningError> {
        let identifier = normalized_bundle_identifier(identifier)
            .ok_or(OpeningError::Bundle(BundleError::InvalidIdentifier))?;

        let mut tried = HashSet::new();
        let mut first_stale = None;
        let mut attempt = |url: Retained<NSURL>| {
            self.check_cancelled()?;
            let standardized = url.standardizedURL().unwrap_or_else(|| url.clone());
            if !tried.insert(standardized) {
                return Ok(None);
            }
            match self.validate_bundle(&url, Some(&identifier)) {
                Ok(()) => Ok(Some(url)),
                Err(OpeningError::Bundle(error)) if error.permits_another_registration() => {
                    first_stale.get_or_insert(error);
                    Ok(None)
                }
                Err(error) => Err(error),
            }
        };

        if let Some(preferred) = (self.preferred)(&identifier)
            && let Some(resolved) = attempt(preferred)?
        {
            return Ok(resolved);
        }
        self.check_cancelled()?;
        let registrations = (self.registrations)(&identifier);
        self.check_cancelled()?;
        for candidate in registrations {
            if let Some(resolved) = attempt(candidate)? {
                return Ok(resolved);
            }
        }
        Err(OpeningError::Bundle(
            first_stale.unwrap_or(BundleError::NotRegistered),
        ))
    }

    fn resolve_launch(
        &self,
        target: &str,
        search_directories: &[&str],
    ) -> Result<(Retained<NSURL>, OpeningSource), OpeningError> {
        let plan = plan_launch(target);
        match plan.kind {
            LaunchTargetKind::InvalidPath => return Err(OpeningError::InvalidPath),
            LaunchTargetKind::ExplicitPath => {
                let url = directory_url(target);
                let is_directory = (self.path_is_directory)(&url);
                self.check_cancelled()?;
                let is_directory = is_directory.ok_or(OpeningError::PathNotFound)?;
                if !is_directory || !has_application_extension(&url) {
                    return Err(OpeningError::InvalidPath);
                }
                self.validate_contents(&url, None, OpeningError::ExplicitPath)?;
                return Ok((url, OpeningSource::ExplicitPath));
            }
            LaunchTargetKind::Search => {}
        }

        for lookup in plan.order {
            match lookup {
                LaunchLookup::Registered => match self.resolve_registered(target) {
                    Ok(url) => return Ok((url, OpeningSource::Registered)),
                    Err(OpeningError::Bundle(error)) if error.permits_lookup_by_name() => {}
                    Err(OpeningError::Bundle(error)) => {
                        return Err(OpeningError::Registered(error));
                    }
                    Err(error) => return Err(error),
                },
                LaunchLookup::Named => {
                    let Some(file_name) = &plan.bundle_file_name else {
                        continue;
                    };
                    let url =
                        installed_name_url(file_name, search_directories, self.path_is_directory);
                    self.check_cancelled()?;
                    if let Some(url) = url {
                        self.validate_contents(&url, None, OpeningError::Named)?;
                        return Ok((url, OpeningSource::Named));
                    }
                }
            }
        }
        Err(OpeningError::Unresolved)
    }
}

fn installed_name_url(
    file_name: &str,
    search_directories: &[&str],
    path_is_directory: &dyn Fn(&NSURL) -> Option<bool>,
) -> Option<Retained<NSURL>> {
    let file_name = NSString::from_str(file_name);
    search_directories
        .iter()
        .filter(|directory| !directory.as_bytes().contains(&0))
        .find_map(|directory| {
            let url = directory_url(directory)
                .URLByAppendingPathComponent_isDirectory(&file_name, true)?;
            (path_is_directory(&url) == Some(true)).then_some(url)
        })
}

fn directory_url(path: &str) -> Retained<NSURL> {
    let path = NSString::from_str(path).stringByExpandingTildeInPath();
    NSURL::fileURLWithPath_isDirectory(&path, true)
}

fn path_is_directory(url: &NSURL) -> Option<bool> {
    let mut is_directory = Bool::NO;
    let path = url.path()?;
    let files = NSFileManager::defaultManager();
    // SAFETY: The directory flag remains writable through the call.
    unsafe { files.fileExistsAtPath_isDirectory(&path, &mut is_directory) }
        .then(|| is_directory.as_bool())
}

#[cfg(test)]
mod tests;
