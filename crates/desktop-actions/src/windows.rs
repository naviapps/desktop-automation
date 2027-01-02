//! Runs actions on Windows.
#[cfg(windows)]
mod desktop;
#[cfg(any(windows, test))]
mod input;
#[cfg(any(windows, test))]
mod target;
#[cfg(windows)]
pub use desktop::{ForegroundTarget, execute};
