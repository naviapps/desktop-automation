#[cfg(target_os = "macos")]
mod macos {
    use std::{
        cell::{Cell, OnceCell},
        env, fs, io,
        path::PathBuf,
        process, thread,
        time::{Duration, Instant},
    };

    use desktop_applications_macos_acceptance::TargetReceipt;
    use objc2::{
        DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
        rc::{Retained, Weak},
        runtime::ProtocolObject,
        sel,
    };
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy as ActivationPolicy, NSApplicationDelegate,
        NSApplicationTerminateReply, NSBackingStoreType, NSWindow, NSWindowStyleMask,
    };
    use objc2_foundation::{
        NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSTimer,
    };

    struct TargetState {
        receipt: PathBuf,
        refuses_close: bool,
        close_requests: Cell<u32>,
        policy_command: Option<PathBuf>,
        requested_policy: Cell<Option<ActivationPolicy>>,
        policy_request_accepted: Cell<bool>,
        policy_timer: OnceCell<Weak<NSTimer>>,
        window: OnceCell<Retained<NSWindow>>,
    }

    define_class!(
        // SAFETY: NSObject has no subclassing requirements and the delegate is main-thread-only.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "NAVDesktopApplicationsAcceptanceTargetDelegate"]
        #[ivars = TargetState]
        struct TargetDelegate;

        // SAFETY: NSObjectProtocol has no additional requirements.
        unsafe impl NSObjectProtocol for TargetDelegate {}

        // SAFETY: Both methods use the AppKit delegate signatures on the main thread.
        unsafe impl NSApplicationDelegate for TargetDelegate {
            #[unsafe(method(applicationDidFinishLaunching:))]
            fn did_finish_launching(&self, _: &NSNotification) {
                let mtm = self.mtm();
                // SAFETY: Disable release on close before showing the window, since the delegate owns it.
                let window = unsafe {
                    let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                        NSWindow::alloc(mtm),
                        NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(520.0, 280.0)),
                        NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Resizable,
                        NSBackingStoreType::Buffered,
                        false,
                    );
                    window.setReleasedWhenClosed(false);
                    window
                };
                window.setTitle(&NSString::from_str("DesktopApplications owned acceptance"));
                window.makeKeyAndOrderFront(None);
                self.ivars().window.set(window).expect("Target launched once");
                self.record(&NSApplication::sharedApplication(mtm));

                if self.ivars().policy_command.is_some() {
                    // SAFETY: The timer is scheduled on the main run loop with the declared selector.
                    let timer = unsafe {
                        NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                            0.05,
                            self,
                            sel!(pollPolicyCommand:),
                            None,
                            true,
                        )
                    };
                    self.ivars().policy_timer
                        .set(Weak::from_retained(&timer))
                        .expect("Target started one policy timer");
                }
            }

            #[unsafe(method(applicationShouldTerminate:))]
            fn should_terminate(&self, app: &NSApplication) -> NSApplicationTerminateReply {
                let state = self.ivars();
                state.close_requests.set(state.close_requests.get() + 1);
                self.record(app);
                if state.refuses_close {
                    NSApplicationTerminateReply::TerminateCancel
                } else {
                    NSApplicationTerminateReply::TerminateNow
                }
            }
        }

        impl TargetDelegate {
            #[unsafe(method(pollPolicyCommand:))]
            fn poll_policy_command(&self, _: &NSTimer) {
                let state = self.ivars();
                let Some(path) = &state.policy_command else {
                    return;
                };
                let Ok(command) = fs::read_to_string(path) else {
                    return;
                };
                let Ok(raw_policy) = command.parse() else {
                    return;
                };
                let policy = ActivationPolicy(raw_policy);
                if matches!(policy, ActivationPolicy::Regular | ActivationPolicy::Accessory)
                    && state.requested_policy.get() != Some(policy)
                {
                    let app = NSApplication::sharedApplication(self.mtm());
                    state.requested_policy.set(Some(policy));
                    state.policy_request_accepted.set(app.setActivationPolicy(policy));
                    self.record(&app);
                }
            }
        }
    );

    impl TargetDelegate {
        fn new(mtm: MainThreadMarker, state: TargetState) -> Retained<Self> {
            let delegate = Self::alloc(mtm).set_ivars(state);
            // SAFETY: Initialize the allocated delegate through NSObject's initializer.
            unsafe { msg_send![super(delegate), init] }
        }

        fn record(&self, app: &NSApplication) {
            let state = self.ivars();
            let receipt = TargetReceipt {
                process_id: i32::try_from(process::id()).expect("A macOS PID fits in i32"),
                close_requests: state.close_requests.get(),
                refuses_close: state.refuses_close,
                activation_policy: app.activationPolicy().0,
                requested_policy: state.requested_policy.get().map_or(-1, |policy| policy.0),
                policy_request_accepted: state.policy_request_accepted.get(),
            };
            if let Err(error) = receipt.write(&state.receipt) {
                eprintln!("Could not write the owned Target receipt: {error}");
                process::exit(1);
            }
        }
    }

    fn watch_owner(owner: libc::pid_t) -> io::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(60);
        thread::Builder::new().spawn(move || {
            // SAFETY: The owner is a positive PID and signal zero only checks for existence.
            while unsafe { libc::kill(owner, 0) } == 0 && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(100));
            }
            // SAFETY: Exit the owned Target without waiting for the main thread.
            unsafe { libc::_exit(1) };
        })?;
        Ok(())
    }

    pub(super) fn run() -> io::Result<()> {
        let mut args = env::args_os().skip(1);
        let (Some(receipt), Some(mode), owner, policy_command, None) = (
            args.next(),
            args.next(),
            args.next(),
            args.next(),
            args.next(),
        ) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected an owned receipt and close mode, optionally the owner PID and policy command",
            ));
        };
        if let Some(owner) = owner {
            let owner = owner
                .to_str()
                .and_then(|owner| owner.parse::<libc::pid_t>().ok())
                .filter(|&owner| owner > 0)
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "Expected the owned Host PID")
                })?;
            watch_owner(owner)?;
        }

        let mtm = MainThreadMarker::new().expect("Target starts on the main thread");
        let app = NSApplication::sharedApplication(mtm);
        let delegate = TargetDelegate::new(
            mtm,
            TargetState {
                receipt: receipt.into(),
                refuses_close: mode == "refuse",
                close_requests: Cell::default(),
                policy_command: policy_command.map(PathBuf::from),
                requested_policy: Cell::default(),
                policy_request_accepted: Cell::default(),
                policy_timer: OnceCell::new(),
                window: OnceCell::new(),
            },
        );
        app.setActivationPolicy(ActivationPolicy::Regular);
        app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        app.run();
        if let Some(timer) = delegate.ivars().policy_timer.get().and_then(Weak::load) {
            timer.invalidate();
        }
        app.setDelegate(None);
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn main() -> std::io::Result<()> {
    macos::run()
}

#[cfg(not(target_os = "macos"))]
fn main() -> std::io::Result<()> {
    Err(std::io::Error::other(
        "The owned application fixture requires macOS.",
    ))
}
