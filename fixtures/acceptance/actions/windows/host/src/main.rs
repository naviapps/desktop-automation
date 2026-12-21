//! Runs the action SDK against a separate owned Win32 fixture on a dedicated desktop.

#[cfg(windows)]
#[path = "controller.rs"]
mod controller;

#[cfg(not(windows))]
fn main() {
    eprintln!("Desktop acceptance requires an owned Windows desktop.");
    std::process::exit(1);
}

#[cfg(windows)]
fn main() {
    if let Err(error) = controller::run_from_args() {
        eprintln!("Desktop Actions acceptance failed: {error}");
        std::process::exit(1);
    }
}
