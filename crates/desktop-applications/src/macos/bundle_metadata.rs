//! Foundation bundle lookup and fresh, bounded reads of macOS bundle metadata.

use crate::macos::bundle_identifier_matches;
use crate::{LaunchLookup, plan_launch, select_display_name};
use objc2::{rc::autoreleasepool, runtime::AnyObject};
use objc2_core_foundation::CFBundle;
use objc2_foundation::{
    NSBundle, NSCharacterSet, NSData, NSDictionary, NSFileManager, NSNotFound,
    NSPropertyListMutabilityOptions, NSPropertyListSerialization, NSString, NSURL,
};
use std::{
    ffi::{CStr, CString, OsStr},
    fmt::Write as _,
    fs::{self, OpenOptions},
    io::Read,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    ptr::NonNull,
};

const MAX_METADATA_BYTES: u64 = 4 * 1024 * 1024;
pub(crate) const MAX_NAME_BYTES: usize = 8 * 1024 * 1024;
const IDENTIFIER_KEY: &str = "CFBundleIdentifier";
const ICON_FILE_KEY: &str = "CFBundleIconFile";
const DISPLAY_NAME_KEY: &str = "CFBundleDisplayName";
const NAME_KEY: &str = "CFBundleName";

pub(crate) struct ResourceProbe {
    pub(crate) revision: String,
    pub(crate) identifier: Option<String>,
}

/// The identity and name of an installed application.
#[derive(Default)]
pub struct InstalledName {
    /// The bundle identifier.
    pub identifier: Option<String>,
    /// The localized name.
    pub display_name: Option<String>,
}

/// The details of an application that the user selected.
pub struct SelectedBundleInfo {
    /// The bundle identifier.
    pub identifier: Option<String>,
    /// The localized name, or the file name if there is none.
    pub display_name: String,
    /// The bundle identifier or path to store as a launch target.
    pub launch_target: Option<String>,
}

/// Reads the selected file URL without consulting installed or running applications.
pub fn selected_bundle_at_url(url: &NSURL) -> Option<SelectedBundleInfo> {
    autoreleasepool(|_| {
        if !url.isFileURL() {
            return None;
        }
        NSBundle::bundleWithURL(url)?;
        let mut localized = [0; libc::PATH_MAX as usize];
        // The directory API reads fresh metadata and understands Foundation bundle layouts.
        let (identifier, names) = CFBundle::info_dictionary_in_directory(Some(url.as_ref()))
            .map(|dictionary| {
                // SAFETY: The plist dictionary holds objects and bridges to NSDictionary.
                // Individual value types are checked when reading the property list.
                let dictionary = unsafe { dictionary.cast_unchecked::<AnyObject, AnyObject>() };
                bundle_names(dictionary.as_ref())
            })
            .unwrap_or_default();
        let launch_target = match identifier
            .as_deref()
            .and_then(selected_launch_lookup)
            .filter(|_| has_application_extension(url))
        {
            Some(LaunchLookup::Registered) => identifier.clone(),
            Some(LaunchLookup::Named) => url.path().map(|path| path.to_string()),
            None => None,
        };
        Some(SelectedBundleInfo {
            identifier,
            display_name: display_name(names, localization_path(url, &mut localized))
                .unwrap_or_else(|| bundle_filename(url)),
            launch_target,
        })
    })
}

/// Reads the current installation, using only the identifier when loading an icon.
pub fn installed_name_at_url(url: &NSURL, identifier_only: bool) -> Option<InstalledName> {
    autoreleasepool(|_| {
        if !url.isFileURL() {
            return None;
        }
        let mut path = [0; libc::PATH_MAX as usize];
        let mut localized = [0; libc::PATH_MAX as usize];
        let bundle = filesystem_path(url, &mut path)
            .map(|path| Path::new(OsStr::from_bytes(path.to_bytes())));
        let (identifier, names) = bundle
            .and_then(|bundle| {
                read(&bundle_layout(bundle).info_plist(bundle), |plist| {
                    let identifier = string(plist, IDENTIFIER_KEY).map(|value| value.to_string());
                    let names = if identifier_only {
                        Default::default()
                    } else {
                        name_values(plist)
                    };
                    (identifier, names)
                })
            })
            .unwrap_or_default();
        let display_name = if identifier_only {
            None
        } else {
            if !NSFileManager::defaultManager().fileExistsAtPath(url.path()?.as_ref()) {
                return None;
            }
            Some(
                display_name(names, localization_path(url, &mut localized))
                    .unwrap_or_else(|| bundle_filename(url)),
            )
        };
        Some(InstalledName {
            identifier,
            display_name,
        })
    })
}

fn bundle_filename(url: &NSURL) -> String {
    url.URLByDeletingPathExtension()
        .and_then(|url| url.lastPathComponent())
        .map_or_else(String::new, |name| name.to_string())
}

fn localization_path<'a>(url: &NSURL, buffer: &'a mut [u8]) -> Option<&'a Path> {
    // The directory lookup selects resources anew, including nonlocalized files.
    let resource = CFBundle::resource_url_in_directory(
        Some(url.as_ref()),
        Some(NSString::from_str("InfoPlist").as_ref()),
        Some(NSString::from_str("strings").as_ref()),
        None,
    )?;
    let path = filesystem_path(resource.as_ref(), buffer)?;
    Some(Path::new(OsStr::from_bytes(path.to_bytes())))
}

pub(crate) fn has_application_extension(url: &NSURL) -> bool {
    url.pathExtension().is_some_and(|extension| {
        extension
            .lowercaseString()
            .isEqualToString(&NSString::from_str("app"))
    })
}

fn selected_launch_lookup(identifier: &str) -> Option<LaunchLookup> {
    if identifier.is_empty() {
        return None;
    }
    let has_invalid_character = autoreleasepool(|_| {
        let identifier = NSString::from_str(identifier);
        [
            NSCharacterSet::whitespaceAndNewlineCharacterSet(),
            NSCharacterSet::controlCharacterSet(),
        ]
        .into_iter()
        .any(|set| identifier.rangeOfCharacterFromSet(&set).location != NSNotFound as usize)
    });
    if has_invalid_character {
        None
    } else {
        plan_launch(identifier).order.first().copied()
    }
}

fn name_values(plist: &NSDictionary) -> [Option<String>; 2] {
    [DISPLAY_NAME_KEY, NAME_KEY].map(|key| bounded_string(plist, key))
}

fn bundle_names(plist: &NSDictionary) -> (Option<String>, [Option<String>; 2]) {
    (
        string(plist, IDENTIFIER_KEY).map(|value| value.to_string()),
        name_values(plist),
    )
}

fn display_name(
    [display_name, name]: [Option<String>; 2],
    localization: Option<&Path>,
) -> Option<String> {
    let [localized_display_name, localized_name] = localization
        .and_then(|path| read(path, name_values))
        .unwrap_or_default();
    select_display_name([localized_display_name, display_name, localized_name, name])
}

fn bounded_string(plist: &NSDictionary, key: &str) -> Option<String> {
    let value = string(plist, key)?.to_string();
    (value.len() <= MAX_NAME_BYTES).then_some(value)
}

pub(crate) fn can_open_url(url: &NSURL, expected_identifier: Option<&NSString>) -> bool {
    let mut buffer = [0; libc::PATH_MAX as usize];
    filesystem_path(url, &mut buffer).is_some_and(|path| can_open(path, expected_identifier))
}

fn filesystem_path<'a>(url: &NSURL, buffer: &'a mut [u8]) -> Option<&'a CStr> {
    // SAFETY: The supplied buffer is writable for the reported length.
    if !url.isFileURL()
        || !unsafe {
            url.getFileSystemRepresentation_maxLength(
                NonNull::from(&mut *buffer).cast(),
                buffer.len(),
            )
        }
    {
        return None;
    }
    CStr::from_bytes_until_nul(buffer).ok()
}

fn can_open(path: &CStr, expected_identifier: Option<&NSString>) -> bool {
    autoreleasepool(|_| {
        let directory = Path::new(OsStr::from_bytes(path.to_bytes()));
        if !directory.is_absolute() {
            return false;
        }
        // Resolve aliases for executable lookup and the bundle-derived executable name.
        // The caller keeps its original URL for the request.
        let Ok(directory) = directory.canonicalize() else {
            return false;
        };
        if !directory.is_dir() {
            return false;
        }
        let layout = bundle_layout(&directory);
        // The admission keys must come from the same current, bounded plist read.
        let executable = read(&layout.info_plist(&directory), |plist| {
            if !string(plist, "CFBundlePackageType")
                .is_some_and(|value| value.isEqualToString(&NSString::from_str("APPL")))
                || expected_identifier.is_some_and(|expected| {
                    !string(plist, IDENTIFIER_KEY)
                        .is_some_and(|identifier| bundle_identifier_matches(&identifier, expected))
                })
            {
                return None;
            }
            let name = bundle_value(plist, "CFBundleExecutable")
                .or_else(|| bundle_value(plist, "NSExecutable"))
                .and_then(|value| value.downcast::<NSString>().ok())
                .map(|value| value.to_string())
                .filter(|name| !name.is_empty());
            let name = match name.as_deref() {
                Some(name) => OsStr::new(name.trim_start_matches('/')),
                None => directory.file_stem()?,
            };
            layout
                .executable_directories
                .iter()
                .find_map(|subdirectory| {
                    let executable = directory.join(subdirectory).join(name);
                    executable.exists().then_some(executable)
                })
        })
        .flatten();
        executable.is_some_and(|path| {
            path.is_file()
                && CString::new(path.as_os_str().as_bytes()).is_ok_and(|path| {
                    // SAFETY: The C string stays valid throughout the access check.
                    unsafe { libc::access(path.as_ptr(), libc::X_OK) == 0 }
                })
        })
    })
}

struct BundleLayout {
    info_directory: &'static str,
    resources_directory: &'static str,
    executable_directories: &'static [&'static str],
}

fn bundle_layout(bundle: &Path) -> BundleLayout {
    if bundle.join("Contents").is_dir() {
        BundleLayout {
            info_directory: "Contents",
            resources_directory: "Contents/Resources",
            executable_directories: &["Contents/MacOS", "Contents", ""],
        }
    } else if bundle.join("Resources").is_dir() {
        BundleLayout {
            info_directory: "Resources",
            resources_directory: "Resources",
            executable_directories: &[""],
        }
    } else if bundle.join("Support Files").is_dir() {
        BundleLayout {
            info_directory: "Support Files",
            resources_directory: "Support Files/Resources",
            executable_directories: &[
                "Support Files/Executables/MacOS",
                "Support Files/Executables",
                "",
            ],
        }
    } else {
        BundleLayout {
            info_directory: "",
            resources_directory: "",
            executable_directories: &[""],
        }
    }
}

impl BundleLayout {
    fn info_plist(&self, bundle: &Path) -> PathBuf {
        let directory = bundle.join(self.info_directory);
        let platform = directory.join("Info-macos.plist");
        if platform.exists() {
            platform
        } else {
            directory.join("Info.plist")
        }
    }
}

fn file_stamp(path: &Path) -> String {
    let mut result = String::new();
    append_file_stamp(&mut result, path);
    result
}

fn append_file_stamp(revision: &mut String, path: &Path) {
    fn append(revision: &mut String, file: &fs::Metadata) {
        write!(
            revision,
            "{}:{}:{}:{}:{}:{}:{}:{:?}",
            file.dev(),
            file.ino(),
            file.len(),
            file.mtime(),
            file.mtime_nsec(),
            file.ctime(),
            file.ctime_nsec(),
            file.created().ok()
        )
        .expect("writing to a String succeeds");
    }

    if !revision.is_empty() {
        revision.push('|');
    }
    write!(revision, "{:?}:", path).expect("writing to a String succeeds");
    let Ok(file) = path.symlink_metadata() else {
        revision.push_str("missing");
        return;
    };
    append(revision, &file);
    if file.is_symlink() {
        revision.push(':');
        match path.metadata() {
            Ok(target) => append(revision, &target),
            Err(_) => revision.push_str("missing"),
        }
    }
}

pub(crate) fn resource_probe(url: &NSURL, include_icon: bool) -> Option<ResourceProbe> {
    let mut buffer = [0; libc::PATH_MAX as usize];
    let path = filesystem_path(url, &mut buffer)?;
    let bundle = Path::new(OsStr::from_bytes(path.to_bytes()));
    if !bundle.exists() {
        return None;
    }
    let layout = bundle_layout(bundle);
    let resources = bundle.join(layout.resources_directory);
    let mut revision = String::new();
    append_file_stamp(&mut revision, bundle);
    if resources != bundle {
        append_file_stamp(&mut revision, &resources);
    }
    let mut localized = [0; libc::PATH_MAX as usize];
    if let Some(path) = localization_path(url, &mut localized) {
        append_file_stamp(&mut revision, path);
    }

    let plist = layout.info_plist(bundle);
    let plist_stamp = file_stamp(&plist);
    let identifier = if include_icon {
        let [identifier, icon_file] = read(&plist, |plist| {
            [IDENTIFIER_KEY, ICON_FILE_KEY]
                .map(|key| string(plist, key).map(|value| value.to_string()))
        })
        .unwrap_or_default();
        // Do not cache a read under a replacement file's revision.
        if bundle_layout(bundle).info_plist(bundle) != plist || file_stamp(&plist) != plist_stamp {
            return None;
        }
        append_file_stamp(&mut revision, &resources.join("Assets.car"));
        if let Some(name) = icon_file.as_deref().filter(|name| !name.is_empty()) {
            let name = name.trim_start_matches('/');
            let path = if Path::new(name).extension().is_none_or(OsStr::is_empty) {
                resources.join(format!("{name}.icns"))
            } else {
                resources.join(name)
            };
            append_file_stamp(&mut revision, &path);
        }
        identifier
    } else {
        None
    };
    revision.push('|');
    revision.push_str(&plist_stamp);
    Some(ResourceProbe {
        revision,
        identifier,
    })
}

fn bundle_value(plist: &NSDictionary, key: &str) -> Option<objc2::rc::Retained<AnyObject>> {
    // Foundation applies macOS-specific dictionary keys before returning bundle metadata.
    plist
        .objectForKey(&NSString::from_str(&format!("{key}-macos")))
        .or_else(|| plist.objectForKey(&NSString::from_str(key)))
}

fn string(plist: &NSDictionary, key: &str) -> Option<objc2::rc::Retained<NSString>> {
    bundle_value(plist, key)?.downcast::<NSString>().ok()
}

fn read<T>(path: &Path, inspect: impl FnOnce(&NSDictionary) -> T) -> Option<T> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC)
        .open(path)
        .ok()?;
    // Inspect the opened descriptor before reading, and bound growth after that check.
    if !file
        .metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() <= MAX_METADATA_BYTES)
    {
        return None;
    }
    let mut bytes = Vec::new();
    if !file
        .take(MAX_METADATA_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_ok_and(|count| count as u64 <= MAX_METADATA_BYTES)
    {
        return None;
    }
    autoreleasepool(|_| {
        let data = NSData::with_bytes(&bytes);
        // No format output is requested, and the parser returns a retained object.
        let plist = unsafe {
            NSPropertyListSerialization::propertyListWithData_options_format_error(
                &data,
                NSPropertyListMutabilityOptions::Immutable,
                std::ptr::null_mut(),
            )
        }
        .ok()?
        .downcast::<NSDictionary>()
        .ok()?;
        Some(inspect(&plist))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT_FIXTURE: AtomicUsize = AtomicUsize::new(0);
            let timestamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let sequence = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "desktop-applications-bundle-{}-{timestamp}-{sequence}",
                std::process::id()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn write_plist(&self, relative: &str, entries: &str) -> PathBuf {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(
                &path,
                format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>{entries}</dict></plist>"
                ),
            )
            .unwrap();
            path
        }

        fn url(&self, relative: &str, directory: bool) -> objc2::rc::Retained<NSURL> {
            let path = self.0.join(relative);
            NSURL::fileURLWithPath_isDirectory(
                &NSString::from_str(path.to_str().unwrap()),
                directory,
            )
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn selected_copies_with_the_same_identifier_keep_their_own_names() {
        let fixture = Fixture::new();
        for (index, (display_name, name, expected)) in [
            ("Chosen Copy", "Bundle Name", "Chosen Copy"),
            ("", "Bundle Name", "Bundle Name"),
            (" \n", "  Bundle 名  ", "  Bundle 名  "),
            ("\t ", "\n ", "Copy 3"),
            ("", "", "Copy 4"),
        ]
        .into_iter()
        .enumerate()
        {
            let bundle = format!("Copy {index}.app");
            fixture.write_plist(
                &format!("{bundle}/Contents/Info.plist"),
                &format!(
                    "<key>CFBundleIdentifier</key><string>com.example.same</string>
                     <key>CFBundleDisplayName</key><string>{display_name}</string>
                     <key>CFBundleName</key><string>{name}</string>"
                ),
            );
            let selected = selected_bundle_at_url(&fixture.url(&bundle, true)).unwrap();
            assert_eq!(selected.identifier.as_deref(), Some("com.example.same"));
            assert_eq!(selected.display_name, expected);
        }
    }

    #[test]
    fn selected_and_installed_names_read_fresh_localization_in_key_order() {
        let fixture = Fixture::new();
        let info = "Localized.app/Contents/Info.plist";
        let base_entries = "<key>CFBundleIdentifier</key><string> com.example.localized </string>
                            <key>CFBundleDevelopmentRegion</key><string>en</string>
                            <key>CFBundleName</key><string>Base Bundle Name</string>";
        fixture.write_plist(
            info,
            &format!(
                "{base_entries}<key>CFBundleDisplayName</key><string>Base Display Name</string>"
            ),
        );
        fixture.write_plist(
            "Registered.app/Contents/Info.plist",
            "<key>CFBundleIdentifier</key><string> com.example.localized </string>
             <key>CFBundleDisplayName</key><string>Registered Copy</string>",
        );
        let localized = "Localized.app/Contents/Resources/en.lproj/InfoPlist.strings";
        let strings = fixture.write_plist(
            localized,
            "<key>CFBundleDisplayName</key><string>Selected Localized Copy</string>",
        );
        let url = fixture.url("Localized.app", true);
        let assert_names = |expected: &str| {
            let selected = selected_bundle_at_url(&url).unwrap();
            let installed = installed_name_at_url(&url, false).unwrap();
            assert_eq!(
                selected.identifier.as_deref(),
                Some(" com.example.localized ")
            );
            assert_eq!(installed.identifier, selected.identifier);
            assert_eq!(selected.display_name, expected);
            assert_eq!(installed.display_name.as_deref(), Some(expected));
            assert!(selected.launch_target.is_none());
        };

        let registered =
            installed_name_at_url(&fixture.url("Registered.app", true), false).unwrap();
        assert_eq!(registered.display_name.as_deref(), Some("Registered Copy"));
        assert_names("Selected Localized Copy");
        fs::write(&strings, r#""CFBundleDisplayName" = "Updated Name";"#).unwrap();
        assert_names("Updated Name");
        fs::write(
            &strings,
            r#""CFBundleDisplayName" = " \n\t"; "CFBundleName" = "Lower Priority";"#,
        )
        .unwrap();
        assert_names("Base Display Name");
        fixture.write_plist(
            localized,
            "<key>CFBundleDisplayName</key><integer>1</integer>
             <key>CFBundleName</key><string>  Localized Bundle Name  </string>
             <key>CFBundleIdentifier</key><string>com.example.other</string>",
        );
        assert_names("Base Display Name");
        fixture.write_plist(info, base_entries);
        assert_names("  Localized Bundle Name  ");
        let nonlocalized = fixture.write_plist(
            "Localized.app/Contents/Resources/InfoPlist.strings",
            "<key>CFBundleDisplayName</key><string>Nonlocalized Display Name</string>",
        );
        assert_names("Nonlocalized Display Name");
        fs::remove_file(nonlocalized).unwrap();
        assert_names("  Localized Bundle Name  ");
        fs::remove_file(strings).unwrap();
        assert_names("Base Bundle Name");
    }

    #[test]
    fn installed_names_fall_back_when_selected_metadata_exceeds_the_read_limit() {
        let fixture = Fixture::new();
        fixture.write_plist(
            "Large.app/Contents/Info.plist",
            &format!(
                "<key>CFBundleIdentifier</key><string>com.example.large</string>
                 <key>CFBundleDisplayName</key><string>Oversized</string>
                 <key>padding</key><string>{}</string>",
                "x".repeat(MAX_METADATA_BYTES as usize)
            ),
        );
        let url = fixture.url("Large.app", true);
        let installed = installed_name_at_url(&url, false).unwrap();
        assert!(installed.identifier.is_none());
        assert_eq!(installed.display_name.as_deref(), Some("Large"));
        let selected = selected_bundle_at_url(&url).unwrap();
        assert_eq!(selected.identifier.as_deref(), Some("com.example.large"));
        assert_eq!(selected.display_name, "Oversized");
    }

    #[test]
    fn selected_lookup_rejects_remote_missing_and_plain_file_urls() {
        let fixture = Fixture::new();
        let remote =
            NSURL::URLWithString(&NSString::from_str("https://example.invalid/Selected.app"))
                .unwrap();
        fs::write(fixture.0.join("Plain File.app"), []).unwrap();
        for url in [
            remote,
            fixture.url("Missing.app", true),
            fixture.url("Plain File.app", false),
        ] {
            assert!(selected_bundle_at_url(&url).is_none());
        }
    }

    #[test]
    fn selected_launch_target_preserves_identifier_spelling_and_foundation_admission() {
        let fixture = Fixture::new();
        for (index, (identifier, lookup)) in [
            ("Team.Éxample", Some(LaunchLookup::Registered)),
            ("undotted", Some(LaunchLookup::Named)),
            ("internal~.tilde", Some(LaunchLookup::Registered)),
            ("good\\id.example", Some(LaunchLookup::Registered)),
            ("", None),
            (" leading.id", None),
            (".bad\u{200b}id", None),
            ("bad\u{feff}.id", None),
            ("bad\u{0085}.id", None),
            ("~bad.id", None),
            ("bad/id", None),
        ]
        .into_iter()
        .enumerate()
        {
            let bundle = format!("Launch {index}.APP");
            fixture.write_plist(
                &format!("{bundle}/Contents/Info.plist"),
                &format!("<key>CFBundleIdentifier</key><string>{identifier}</string>"),
            );
            let url = fixture.url(&bundle, true);
            let selected = selected_bundle_at_url(&url).unwrap();
            let target = match lookup {
                Some(LaunchLookup::Registered) => Some(identifier.to_owned()),
                Some(LaunchLookup::Named) => Some(url.path().unwrap().to_string()),
                None => None,
            };
            assert_eq!(selected.identifier.as_deref(), Some(identifier));
            assert_eq!(selected.launch_target, target, "{identifier:?}");
        }
    }

    #[test]
    fn selected_lookup_supports_flat_bundles_and_keeps_the_symlink_path() {
        let fixture = Fixture::new();
        let link = "Selected # %2F Cafe\u{301}.APP";
        const ENTRIES: &str = "<key>CFBundleIdentifier</key><string>flat</string>
                              <key>CFBundleName</key><string>Selected</string>";
        fixture.write_plist("Selected.app/Info.plist", ENTRIES);
        fixture.write_plist("Selected.bundle/Info.plist", ENTRIES);
        std::os::unix::fs::symlink("Selected.app", fixture.0.join(link)).unwrap();
        for (bundle, launches) in [
            ("Selected.app", true),
            ("Selected.bundle", false),
            (link, true),
        ] {
            let url = fixture.url(bundle, true);
            let selected = selected_bundle_at_url(&url).unwrap();
            assert_eq!(selected.identifier.as_deref(), Some("flat"));
            assert_eq!(selected.display_name, "Selected");
            assert_eq!(
                selected.launch_target,
                launches.then(|| url.path().unwrap().to_string())
            );
        }
    }

    #[test]
    fn selected_lookup_reads_relative_and_file_reference_urls() {
        let fixture = Fixture::new();
        let bundle = "Selected # %2F Cafe\u{301}.app";
        fixture.write_plist(
            &format!("{bundle}/Contents/Info.plist"),
            "<key>CFBundleIdentifier</key><string>com.example.selected</string>
             <key>CFBundleDisplayName</key><string>Selected Copy</string>",
        );
        let url = fixture.url(bundle, true);
        let relative = NSURL::fileURLWithPath_isDirectory_relativeToURL(
            &NSString::from_str(bundle),
            true,
            Some(&fixture.url("", true)),
        );
        for url in [
            relative,
            fixture.url(bundle, false),
            url.fileReferenceURL().unwrap(),
        ] {
            let selected = selected_bundle_at_url(&url).unwrap();
            assert_eq!(selected.identifier.as_deref(), Some("com.example.selected"));
            assert_eq!(selected.display_name, "Selected Copy");
            assert_eq!(
                selected.launch_target.as_deref(),
                Some("com.example.selected")
            );
        }
    }

    #[test]
    fn opening_rechecks_replaced_package_type_identifier_and_executable() {
        use std::os::unix::fs::PermissionsExt;

        let fixture = Fixture::new();
        const INFO: &str = "Current.app/Contents/Info.plist";
        const TEMPORARY: &str = "Current.app/Contents/Replacement.plist";
        let entries = |package: &str, identifier: &str, executable: &str| {
            format!(
                "<key>CFBundlePackageType</key><string>{package}</string>
                 <key>CFBundleIdentifier</key><string>{identifier}</string>
                 <key>CFBundleExecutable</key><string>{executable}</string>"
            )
        };
        let plist = fixture.write_plist(INFO, &entries("APPL", "com.example.current", "Old"));
        let executable = fixture.0.join("Current.app/Contents/MacOS/Old");
        fs::create_dir(executable.parent().unwrap()).unwrap();
        fs::write(&executable, b"#!/bin/sh\n").unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
        let url = fixture.url("Current.app", true);
        let expected = NSString::from_str("com.example.current");
        let cached = NSBundle::bundleWithURL(&url).unwrap();
        assert!(cached.executableURL().is_some());
        assert!(can_open_url(&url, None));
        assert!(can_open_url(&url, Some(&expected)));

        let replace = |package, identifier, executable| {
            let replacement =
                fixture.write_plist(TEMPORARY, &entries(package, identifier, executable));
            fs::rename(replacement, &plist).unwrap();
        };
        for (package, identifier, executable) in [
            ("BNDL", "com.example.current", "Old"),
            ("APPL", "com.example.current", "Missing"),
        ] {
            replace(package, identifier, executable);
            assert!(!can_open_url(&url, None));
            assert!(!can_open_url(&url, Some(&expected)));
        }
        replace("APPL", "com.example.other", "Old");
        assert!(can_open_url(&url, None));
        assert!(!can_open_url(&url, Some(&expected)));
        replace("APPL", "com.example.current", "Old");
        assert!(can_open_url(&url, Some(&expected)));
        let platform = fixture.write_plist(
            TEMPORARY,
            &format!(
                "{}<key>CFBundlePackageType-macos</key><string>APPL</string>
                 <key>CFBundleIdentifier-macos</key><string>com.example.current</string>
                 <key>CFBundleExecutable-macos</key><string>Old</string>",
                entries("BNDL", "com.example.other", "Missing"),
            ),
        );
        fs::rename(platform, &plist).unwrap();
        assert!(can_open_url(&url, Some(&expected)));
        fs::write(&plist, vec![b'x'; MAX_METADATA_BYTES as usize + 1]).unwrap();
        assert!(!can_open_url(&url, None));
        assert!(!can_open_url(&url, Some(&expected)));
    }

    #[test]
    fn opening_preserves_flat_platform_and_bundle_derived_executables() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let fixture = Fixture::new();
        let expected = NSString::from_str("com.example.layout");
        for (bundle, plist, executable, key) in [
            ("Flat.app", "Info.plist", "Run", Some("CFBundleExecutable")),
            ("Legacy.app", "Info.plist", "Run", Some("NSExecutable")),
            (
                "Resources.app",
                "Resources/Info.plist",
                "Run",
                Some("CFBundleExecutable"),
            ),
            (
                "Support.app",
                "Support Files/Info.plist",
                "Support Files/Executables/MacOS/Run",
                Some("CFBundleExecutable"),
            ),
            (
                "Normal.app",
                "Contents/Info.plist",
                "Contents/Run",
                Some("CFBundleExecutable"),
            ),
            (
                "Platform.app",
                "Contents/Info-macos.plist",
                "Contents/MacOS/Run",
                Some("CFBundleExecutable"),
            ),
            (
                "Derived.app",
                "Contents/Info.plist",
                "Contents/MacOS/Derived",
                None,
            ),
        ] {
            let info = format!(
                "<key>CFBundlePackageType</key><string>APPL</string>
                 <key>CFBundleIdentifier</key><string>com.example.layout</string>{}",
                key.map_or_else(String::new, |key| format!(
                    "<key>{key}</key><string>Run</string>"
                )),
            );
            fixture.write_plist(&format!("{bundle}/{plist}"), &info);
            let path = fixture.0.join(bundle).join(executable);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, b"#!/bin/sh\n").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            let url = fixture.url(bundle, true);
            assert!(can_open_url(&url, Some(&expected)), "{bundle}");
            assert_eq!(
                installed_name_at_url(&url, true)
                    .unwrap()
                    .identifier
                    .as_deref(),
                Some("com.example.layout"),
            );
            let relative = NSURL::fileURLWithPath_isDirectory_relativeToURL(
                &NSString::from_str(bundle),
                true,
                Some(&fixture.url("", true)),
            );
            assert!(can_open_url(&relative, Some(&expected)), "{bundle}");
        }
        symlink("Derived.app", fixture.0.join("Alias.app")).unwrap();
        assert!(can_open_url(
            &fixture.url("Alias.app", true),
            Some(&expected)
        ));
    }

    #[test]
    fn resource_probe_tracks_selected_names_and_icon_assets() {
        let fixture = Fixture::new();
        fixture.write_plist(
            "Icon.app/Contents/Info.plist",
            "<key>CFBundleIdentifier</key><string>com.example.icon</string>
             <key>CFBundleIconFile</key><string>Icon</string>",
        );
        let localization = fixture.write_plist(
            "Icon.app/Contents/Resources/InfoPlist.strings",
            "<key>CFBundleDisplayName</key><string>Original</string>",
        );
        let icon_file = localization.with_file_name("Icon.icns");
        fs::write(&icon_file, b"original").unwrap();
        let url = fixture.url("Icon.app", true);
        let icon = resource_probe(&url, true).unwrap();
        let name = resource_probe(&url, false).unwrap();
        assert_eq!(icon.identifier.as_deref(), Some("com.example.icon"));
        assert!(name.identifier.is_none());
        fs::write(&icon_file, b"different icon").unwrap();
        assert_ne!(resource_probe(&url, true).unwrap().revision, icon.revision);
        assert_eq!(resource_probe(&url, false).unwrap().revision, name.revision);
        fs::write(&localization, r#""CFBundleDisplayName" = "Revised Name";"#).unwrap();
        assert_ne!(resource_probe(&url, false).unwrap().revision, name.revision);
        assert_eq!(
            installed_name_at_url(&url, false)
                .unwrap()
                .display_name
                .as_deref(),
            Some("Revised Name"),
        );
    }
}
