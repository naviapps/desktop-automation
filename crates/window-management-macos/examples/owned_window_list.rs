use std::process::ExitCode;

fn main() -> ExitCode {
    #[cfg(target_os = "macos")]
    {
        macos::main()
    }
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("Owned Core Graphics acceptance requires macOS");
        ExitCode::FAILURE
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::path::PathBuf;
    use std::process::ExitCode;
    use std::time::{Duration, Instant};

    use objc2::rc::{Retained, autoreleasepool};
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSScreen, NSWindow,
        NSWindowAnimationBehavior, NSWindowStyleMask,
    };
    use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect};
    use objc2_core_graphics::{
        CGRectGetMidX, CGRectGetMidY, CGRectIntersection, CGRectIsEmpty,
        CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
        kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer, kCGWindowNumber, kCGWindowOwnerPID,
    };
    use objc2_foundation::{
        NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSRunLoop, NSSize, NSString,
    };
    use serde_json::{Value, json};
    use window_management::{Rect, SnapshotFilter};
    use window_management_macos::{Query, Selection, WindowSnapshot};

    fn owned_guest_evidence() -> Result<(Value, Option<PathBuf>), &'static str> {
        if std::env::var("DESKTOP_AUTOMATION_OWNED_GUEST").as_deref() != Ok("1") {
            return Err("DESKTOP_AUTOMATION_OWNED_GUEST=1 is required");
        }
        let metadata = |name, length| {
            std::env::var(name).ok().filter(|value| {
                value.len() == length
                    && value
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            })
        };
        let commit = metadata("DESKTOP_AUTOMATION_SOURCE_COMMIT", 40)
            .ok_or("Missing or invalid source commit")?;
        let fingerprint = metadata("DESKTOP_AUTOMATION_SOURCE_FINGERPRINT", 64)
            .ok_or("Missing or invalid source fingerprint")?;
        let artifacts = std::env::var_os("DESKTOP_AUTOMATION_ARTIFACTS_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        if artifacts
            .as_ref()
            .is_some_and(|directory| !directory.is_absolute())
        {
            return Err("The owned CG artifact directory must be absolute");
        }
        Ok((
            json!({ "sourceCommit": commit, "sourceFingerprint": fingerprint }),
            artifacts,
        ))
    }

    pub fn main() -> ExitCode {
        let (mut report, artifacts) = match owned_guest_evidence() {
            Ok(evidence) => evidence,
            Err(message) => {
                eprintln!("OWNED_CG_ENVIRONMENT: {message}");
                return ExitCode::FAILURE;
            }
        };
        let outcome = autoreleasepool(|_| run());
        let status = match outcome {
            Ok(front_was_listed) => {
                report["result"] = json!("passed");
                report["fullyTransparentOverlap"] = json!({
                    "frontReturnedInOnScreenList": front_was_listed,
                });
                ExitCode::SUCCESS
            }
            Err(message) => {
                report["result"] = json!("failed");
                report["failure"] = json!(message);
                ExitCode::FAILURE
            }
        };
        let report = report.to_string();
        println!("WINDOW_MANAGEMENT_OWNED_CG {report}");
        if let Some(directory) = artifacts
            && let Err(error) = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(directory.join("window-management-owned-cg.json"))
                .and_then(|mut file| std::io::Write::write_all(&mut file, report.as_bytes()))
        {
            eprintln!("OWNED_CG_ENVIRONMENT: Could not write acceptance evidence: {error}");
            return ExitCode::FAILURE;
        }
        status
    }

    fn run() -> Result<bool, &'static str> {
        let main = MainThreadMarker::new().ok_or("A main thread is required")?;
        let bounds = NSScreen::screens(main)
            .firstObject()
            .map(|screen| screen.visibleFrame())
            .filter(|bounds| bounds.size.width >= 320.0 && bounds.size.height >= 240.0)
            .ok_or("A usable WindowServer display is unavailable")?;
        let application = NSApplication::sharedApplication(main);
        let previous_policy = application.activationPolicy();
        if previous_policy == NSApplicationActivationPolicy::Prohibited
            && !application.setActivationPolicy(NSApplicationActivationPolicy::Accessory)
        {
            return Err("The process cannot present its owned windows");
        }
        application.finishLaunching();
        let width = (bounds.size.width * 0.6).min(360.0);
        let height = (bounds.size.height * 0.6).min(240.0);
        let frame = NSRect::new(
            NSPoint::new(
                CGRectGetMidX(bounds) - width / 2.0,
                CGRectGetMidY(bounds) - height / 2.0,
            ),
            NSSize::new(width, height),
        );
        let outcome = exercise_windows(main, frame);
        // Restore the process policy after the owned windows are closed, including on failure.
        if application.activationPolicy() != previous_policy {
            application.setActivationPolicy(previous_policy);
        }
        let front_was_listed = outcome?;
        if application.activationPolicy() != previous_policy {
            return Err("The process activation policy was not restored");
        }
        Ok(front_was_listed)
    }

    struct OwnedWindow {
        window: Retained<NSWindow>,
        closed: bool,
    }

    impl OwnedWindow {
        fn new(main: MainThreadMarker, frame: NSRect, title: &str) -> Self {
            // The Rust owner releases the window after close.
            let window = unsafe {
                let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                    NSWindow::alloc(main),
                    frame,
                    NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
                    NSBackingStoreType::Buffered,
                    false,
                );
                window.setReleasedWhenClosed(false);
                window
            };
            window.setTitle(&NSString::from_str(title));
            window.setAnimationBehavior(NSWindowAnimationBehavior::None);
            window.orderFrontRegardless();
            Self {
                window,
                closed: false,
            }
        }

        fn identifier(&self) -> Result<u32, &'static str> {
            u32::try_from(self.window.windowNumber())
                .ok()
                .filter(|id| *id != 0)
                .ok_or("An owned window did not receive a CG identifier")
        }

        fn close(&mut self) {
            if !self.closed {
                self.window.orderOut(None);
                self.window.close();
                self.closed = true;
            }
        }
    }

    impl Drop for OwnedWindow {
        fn drop(&mut self) {
            self.close();
        }
    }

    fn exercise_windows(main: MainThreadMarker, frame: NSRect) -> Result<bool, &'static str> {
        let mut back = OwnedWindow::new(main, frame, "Window Management owned CG back");
        let mut front = OwnedWindow::new(main, frame, "Window Management owned CG front");
        let back_id = back.identifier()?;
        let front_id = front.identifier()?;
        if front_id == back_id {
            return Err("The owned windows share a CG identifier");
        }
        let process = i32::try_from(std::process::id())
            .map_err(|_| "The process has no valid CG owner identifier")?;
        let identifiers = [front_id, back_id];
        let filter = SnapshotFilter {
            included_owner_process_identifiers: [i64::from(process)].into(),
            included_window_identifiers: identifiers.map(u64::from).into(),
            ..SnapshotFilter::default()
        };
        let list = Query::new(Selection::All, &filter);
        let on_screen = |message, observe: &dyn Fn(&[RawWindow]) -> bool| {
            wait_for(message, || {
                raw_owned_windows(identifiers, process).filter(|rows| observe(rows))
            })
        };

        let initial = on_screen(
            "WindowServer did not publish both owned windows in order",
            &|rows| matches_order(rows, &identifiers),
        )?;
        expect_windows(list, &identifiers, "The snapshot list changed the CG order")?;
        for row in &initial {
            let query = Query::new(Selection::Window(row.id), &filter);
            let snapshots = expect_windows(
                query,
                &[row.id],
                "The known-ID query changed the window identity",
            )?;
            let snapshot = &snapshots[0];
            if snapshot.owner_process_identifier != process || snapshot.frame != rect(row.frame) {
                return Err("The known-ID query changed the owner or CG frame");
            }
        }
        let overlap = CGRectIntersection(initial[0].frame, initial[1].frame);
        if CGRectIsEmpty(overlap) {
            return Err("The owned CG frames do not overlap");
        }
        let hit = Query::new(
            Selection::AtPoint {
                x: CGRectGetMidX(overlap),
                y: CGRectGetMidY(overlap),
            },
            &filter,
        );
        let first = Query::new(Selection::First, &filter);
        let expect_topmost = |id, message| {
            expect_windows(first, &[id], message)?;
            let expected = expect_windows(hit, &[id], message)?
                .into_iter()
                .next()
                .and_then(|window| window.owner_bundle_identifier);
            if hit.read_first_owner_bundle_identifier() != expected {
                return Err("The owner-only hit disagreed with the owned snapshot");
            }
            Ok(())
        };
        expect_topmost(front_id, "The first query or hit missed the front window")?;

        front.window.setAlphaValue(0.0);
        let transparent = on_screen(
            "WindowServer did not update the front window alpha",
            &|rows| {
                rows.iter().any(|row| row.id == back_id)
                    && rows
                        .iter()
                        .find(|row| row.id == front_id)
                        .is_none_or(|row| row.alpha == Some(0.0))
            },
        )?;
        let front_was_listed = transparent.iter().any(|row| row.id == front_id);
        expect_windows(hit, &[back_id], "A fully transparent window won the hit")?;
        if front_was_listed {
            let order: Vec<_> = transparent.iter().map(|row| row.id).collect();
            expect_windows(
                list,
                &order,
                "The snapshot list filtered out the transparent window",
            )?;
        }

        front.window.setAlphaValue(1.0);
        front.window.orderFrontRegardless();
        on_screen(
            "WindowServer did not restore the front window opacity",
            &|rows| matches_order(rows, &identifiers) && rows[0].alpha == Some(1.0),
        )?;
        expect_topmost(
            front_id,
            "The first query or hit missed the restored front window",
        )?;

        back.window.orderFrontRegardless();
        on_screen("WindowServer did not reorder both owned windows", &|rows| {
            matches_order(rows, &[back_id, front_id])
        })?;
        expect_windows(
            list,
            &[back_id, front_id],
            "The snapshot list missed the reordered windows",
        )?;
        expect_topmost(
            back_id,
            "The first query or hit missed the reordered window",
        )?;

        back.close();
        on_screen("The closed window remained on screen", &|rows| {
            matches_order(rows, &[front_id])
        })?;
        expect_windows(
            list,
            &[front_id],
            "A fresh snapshot list retained the closed window",
        )?;
        expect_topmost(
            front_id,
            "A fresh first query or hit missed the remaining window",
        )?;

        front.close();
        on_screen("Owned windows remained on screen after cleanup", &|rows| {
            rows.is_empty()
        })?;
        if back.window.isVisible() || front.window.isVisible() {
            return Err("An owned window remained visible after cleanup");
        }
        Ok(front_was_listed)
    }

    fn expect_windows(
        query: Query<'_>,
        expected: &[u32],
        message: &'static str,
    ) -> Result<Vec<WindowSnapshot>, &'static str> {
        let snapshots = query
            .read()
            .ok_or("The native query could not read the window list")?;
        let matches = snapshots
            .iter()
            .map(|row| row.window_identifier)
            .eq(expected.iter().copied());
        matches.then_some(snapshots).ok_or(message)
    }

    fn wait_for<T>(
        message: &'static str,
        mut observe: impl FnMut() -> Option<T>,
    ) -> Result<T, &'static str> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let run_loop = NSRunLoop::currentRunLoop();
        // AppKit can process its own events while WindowServer publishes a change.
        let mode = unsafe { NSDefaultRunLoopMode };
        loop {
            if let Some(value) = observe() {
                return Ok(value);
            }
            if Instant::now() >= deadline {
                return Err(message);
            }
            autoreleasepool(|_| {
                run_loop.runMode_beforeDate(mode, &NSDate::dateWithTimeIntervalSinceNow(0.02));
            });
        }
    }

    struct RawWindow {
        id: u32,
        frame: CGRect,
        alpha: Option<f64>,
    }

    fn matches_order(rows: &[RawWindow], expected: &[u32]) -> bool {
        rows.iter().map(|row| row.id).eq(expected.iter().copied())
    }

    fn raw_owned_windows(identifiers: [u32; 2], process: i32) -> Option<Vec<RawWindow>> {
        let array = CGWindowListCopyWindowInfo(
            CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
            0,
        )?;
        // Read the raw Core Graphics observations independently of the SDK query.
        let rows = unsafe { array.cast_unchecked::<CFType>() };
        let owned = rows
            .iter()
            .filter_map(|row| {
                let row = row.downcast::<CFDictionary>().ok()?;
                let row = unsafe { row.cast_unchecked::<CFString, CFType>() };
                let number = |key: &CFString| -> Option<CFRetained<CFNumber>> {
                    row.get(key)?.downcast::<CFNumber>().ok()
                };
                let id = u32::try_from(number(unsafe { kCGWindowNumber })?.as_i64()?).ok()?;
                if !identifiers.contains(&id)
                    || number(unsafe { kCGWindowOwnerPID })?.as_i32()? != process
                    || number(unsafe { kCGWindowLayer })?.as_i32()? != 0
                {
                    return None;
                }
                let bounds = row.get(unsafe { kCGWindowBounds })?;
                let mut frame = CGRect::default();
                let found = unsafe {
                    CGRectMakeWithDictionaryRepresentation(
                        Some(bounds.downcast_ref::<CFDictionary>()?),
                        &mut frame,
                    )
                };
                if !found || CGRectIsEmpty(frame) {
                    return None;
                }
                let alpha = number(unsafe { kCGWindowAlpha }).and_then(|value| value.as_f64());
                Some(RawWindow { id, frame, alpha })
            })
            .collect();
        Some(owned)
    }

    fn rect(frame: CGRect) -> Rect {
        Rect {
            x: frame.origin.x,
            y: frame.origin.y,
            width: frame.size.width,
            height: frame.size.height,
        }
    }
}
