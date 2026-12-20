use crate::run::{ActionRun, DispatchError};

impl ActionRun {
    /// Starts the claimed launch after host approval, on the macOS main thread.
    /// Check cancellation synchronously before opening. A panicking check cancels the launch.
    /// Completion may run inline or on any thread once the result is staged. A dropped run
    /// abandons unstaged results.
    pub fn begin_application_launch(
        &self,
        id: u64,
        is_cancelled: impl Fn() -> bool,
        complete: impl Fn() + Send + Sync + 'static,
    ) -> Result<(), DispatchError> {
        #[cfg(target_os = "macos")]
        let main = objc2::MainThreadMarker::new();
        #[cfg(target_os = "macos")]
        let on_main_thread = Some(main.is_some());
        #[cfg(not(target_os = "macos"))]
        let on_main_thread = None;

        let method = self.take_application_launch(id, on_main_thread)?;

        #[cfg(target_os = "macos")]
        {
            use desktop_actions::Method;

            let Method::LaunchApplication { value } = method else {
                unreachable!("only application launches are admitted");
            };
            let step = self.native_completion(id);
            let started = crate::native::application::launch(
                main.expect("application launch requires the main thread"),
                &value,
                || {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(&is_cancelled))
                        .unwrap_or(true)
                },
                move |result| {
                    if step.finish(result) {
                        complete();
                    }
                },
            );
            if !started {
                self.restore_application_launch(id, value);
                return Err(DispatchError::Cancelled);
            }
            Ok(())
        }

        #[cfg(not(target_os = "macos"))]
        {
            let _ = (method, is_cancelled, complete);
            unreachable!("claimed application launches require macOS")
        }
    }
}
