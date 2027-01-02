use crate::Method;
use crate::macos::run::{ActionRun, DispatchError};

impl ActionRun {
    /// Starts a step with [`Dispatch::ApplicationLaunch`]. Advance with
    /// [`AdvanceOutcome::Commit`] once `complete` runs, which can be before this returns and on any
    /// thread. It never runs if you drop the run first.
    ///
    /// `check` says whether to go on, as in [`ActionRun::perform_step`]. If it returns false or
    /// panics, the result is [`DispatchError::Cancelled`] and the step is still outstanding.
    ///
    /// [`AdvanceOutcome::Commit`]: crate::macos::AdvanceOutcome::Commit
    /// [`Dispatch::ApplicationLaunch`]: crate::macos::Dispatch::ApplicationLaunch
    pub fn launch_application(
        &self,
        id: u64,
        check: impl Fn() -> bool,
        complete: impl Fn() + Send + Sync + 'static,
    ) -> Result<(), DispatchError> {
        let main = objc2::MainThreadMarker::new();
        let method = self.take_application_launch(id, main.is_some())?;

        let Method::LaunchApplication { value } = method else {
            unreachable!("only application launches are admitted");
        };
        let step = self.native_completion(id);
        let started = crate::macos::native::application::launch(
            main.expect("application launch requires the main thread"),
            &value,
            || !std::panic::catch_unwind(std::panic::AssertUnwindSafe(&check)).unwrap_or(false),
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
}
