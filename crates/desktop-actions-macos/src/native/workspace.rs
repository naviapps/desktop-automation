use crate::failure;
use desktop_actions::{ActionResult, ErrorCode, Method};
use objc2::{MainThreadMarker, rc::Retained, rc::autoreleasepool, runtime::Bool};
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSArray, NSFileManager, NSString, NSURL, NSURLComponents, NSURLQueryItem};

pub(super) fn perform(
    _main: MainThreadMarker,
    method: Method,
    check: impl FnMut() -> bool,
) -> ActionResult {
    autoreleasepool(|_| {
        dispatch(method, check, |url| {
            NSWorkspace::sharedWorkspace().openURL(url)
        })
    })
}

fn dispatch(
    method: Method,
    mut check: impl FnMut() -> bool,
    open: impl FnOnce(&NSURL) -> bool,
) -> ActionResult {
    type PrepareUrl = fn(&str) -> Result<Retained<NSURL>, ActionResult>;
    let (value, open_failure, prepare): (_, _, PrepareUrl) = match method {
        Method::OpenUrl { value } => (value, "Failed to open URL", web_url),
        Method::OpenFolder { value } => (value, "Failed to open folder", folder_url),
        Method::RunShortcut { value } => (value, "Failed to run shortcut", shortcut_url),
        _ => unreachable!("only workspace methods are admitted"),
    };
    if !check() {
        return failure(ErrorCode::OpenFailed, open_failure, None);
    }
    let url = match prepare(&value) {
        Ok(url) => url,
        Err(error) => return error,
    };
    if check() && open(&url) {
        ActionResult::success()
    } else {
        failure(ErrorCode::OpenFailed, open_failure, None)
    }
}

fn web_url(value: &str) -> Result<Retained<NSURL>, ActionResult> {
    NSURL::URLWithString_encodingInvalidCharacters(&NSString::from_str(value), true).ok_or_else(
        || {
            failure(
                ErrorCode::InternalError,
                "The native URL bridge rejected a validated URL",
                None,
            )
        },
    )
}

fn folder_url(path: &str) -> Result<Retained<NSURL>, ActionResult> {
    let expanded = NSString::from_str(path).stringByExpandingTildeInPath();
    let url = NSURL::fileURLWithPath(&expanded);
    let mut is_directory = Bool::NO;
    if url.path().is_some_and(|path| {
        // The local BOOL stays valid for the synchronous directory check.
        unsafe {
            NSFileManager::defaultManager().fileExistsAtPath_isDirectory(&path, &mut is_directory)
        }
    }) && is_directory.as_bool()
    {
        Ok(url)
    } else {
        Err(failure(ErrorCode::NotFound, "Folder does not exist", None))
    }
}

fn shortcut_url(name: &str) -> Result<Retained<NSURL>, ActionResult> {
    let components = NSURLComponents::new();
    components.setScheme(Some(&NSString::from_str("shortcuts")));
    components.setHost(Some(&NSString::from_str("run-shortcut")));
    let name = NSString::from_str(name);
    let item = NSURLQueryItem::queryItemWithName_value(&NSString::from_str("name"), Some(&name));
    components.setQueryItems(Some(&NSArray::from_retained_slice(&[item])));
    components.URL().ok_or_else(|| {
        failure(
            ErrorCode::InternalError,
            "Failed to build shortcut URL",
            None,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::NSHomeDirectory;
    use std::{
        cell::Cell,
        fs,
        os::unix::fs::symlink,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        time::SystemTime,
    };

    struct FolderFixture(PathBuf);

    impl FolderFixture {
        fn new() -> Self {
            static NEXT_ID: AtomicU64 = AtomicU64::new(0);
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let nonce = SystemTime::UNIX_EPOCH.elapsed().unwrap().as_nanos();
            let path = std::env::temp_dir().join(format!(
                "desktop-actions-{}-{nonce}-{id}",
                std::process::id()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for FolderFixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn open_url_preserves_foundation_encoding_and_hostless_schemes() {
        for (input, expected) in [
            (
                "https://example.com/path?q=1",
                "https://example.com/path?q=1",
            ),
            ("mailto:test@example.com", "mailto:test@example.com"),
            (
                "test:open/例 path?q=a%2Bb",
                "test:open/%E4%BE%8B%20path?q=a%2Bb",
            ),
        ] {
            let result = autoreleasepool(|_| {
                dispatch(
                    Method::OpenUrl {
                        value: input.into(),
                    },
                    || true,
                    |url| {
                        assert_eq!(url.absoluteString().unwrap().to_string(), expected);
                        true
                    },
                )
            });
            assert_eq!(result, ActionResult::success());
        }
    }

    #[test]
    fn run_shortcut_keeps_the_name_in_one_escaped_query_item() {
        let name = "\u{200B}例 =+&?#%/";
        let result = autoreleasepool(|_| {
            dispatch(
                Method::RunShortcut { value: name.into() },
                || true,
                |url| {
                    assert_eq!(
                        url.absoluteString().unwrap().to_string(),
                        "shortcuts://run-shortcut?name=%E2%80%8B%E4%BE%8B%20%3D+%26?%23%25/"
                    );
                    let components =
                        NSURLComponents::componentsWithURL_resolvingAgainstBaseURL(url, false)
                            .unwrap();
                    let items = components.queryItems().unwrap();
                    assert_eq!(items.count(), 1);
                    let item = items.objectAtIndex(0);
                    assert_eq!(item.name().to_string(), "name");
                    assert_eq!(item.value().unwrap().to_string(), name);
                    true
                },
            )
        });
        assert_eq!(result, ActionResult::success());
    }

    #[test]
    fn open_folder_resolves_directories_and_rejects_other_paths() {
        let fixture = FolderFixture::new();
        let directory = fixture.0.join("Example\u{200B} #（例）");
        fs::create_dir(&directory).unwrap();
        let directory_link = fixture.0.join("directory link");
        symlink(&directory, &directory_link).unwrap();
        let file = fixture.0.join("file");
        fs::write(&file, []).unwrap();
        autoreleasepool(|_| {
            for path in [directory, directory_link] {
                let path = path.to_str().unwrap();
                let result = dispatch(
                    Method::OpenFolder { value: path.into() },
                    || true,
                    |url| {
                        assert!(url.isFileURL());
                        assert_eq!(url.path().unwrap().to_string(), path);
                        true
                    },
                );
                assert_eq!(result, ActionResult::success());
            }
            for path in [fixture.0.join("missing"), file] {
                let result = dispatch(
                    Method::OpenFolder {
                        value: path.to_str().unwrap().into(),
                    },
                    || true,
                    |_| panic!("an unavailable directory must not open"),
                );
                assert_eq!(
                    result,
                    failure(ErrorCode::NotFound, "Folder does not exist", None)
                );
            }
        });
    }

    #[test]
    fn open_folder_expands_the_home_directory_without_opening_it() {
        autoreleasepool(|_| {
            let result = dispatch(
                Method::OpenFolder { value: "~".into() },
                || true,
                |url| {
                    assert_eq!(url.path().unwrap(), NSHomeDirectory());
                    true
                },
            );
            assert_eq!(result, ActionResult::success());
        });
    }

    #[test]
    fn workspace_rejection_reports_the_failed_action() {
        let fixture = FolderFixture::new();
        for (method, message) in [
            (
                Method::OpenUrl {
                    value: "https://example.com/".into(),
                },
                "Failed to open URL",
            ),
            (
                Method::OpenFolder {
                    value: fixture.0.to_str().unwrap().into(),
                },
                "Failed to open folder",
            ),
            (
                Method::RunShortcut {
                    value: "Example".into(),
                },
                "Failed to run shortcut",
            ),
        ] {
            let result = autoreleasepool(|_| dispatch(method, || true, |_| false));
            assert_eq!(result, failure(ErrorCode::OpenFailed, message, None));
        }
    }

    #[test]
    fn cancellation_before_or_during_preparation_prevents_the_workspace_request() {
        let fixture = FolderFixture::new();
        for accepted_checks in [0, 1] {
            let checks = Cell::new(0);
            let result = autoreleasepool(|_| {
                dispatch(
                    Method::OpenFolder {
                        value: fixture.0.to_str().unwrap().into(),
                    },
                    || {
                        let count = checks.get();
                        checks.set(count + 1);
                        count < accepted_checks
                    },
                    |_| panic!("a cancelled workspace request must not open"),
                )
            });
            assert_eq!(checks.get(), accepted_checks + 1);
            assert_eq!(
                result,
                failure(ErrorCode::OpenFailed, "Failed to open folder", None)
            );
        }
    }
}
