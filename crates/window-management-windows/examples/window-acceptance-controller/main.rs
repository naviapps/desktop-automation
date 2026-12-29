//! Exercises the native Windows adapter against an owned separate process.

#[cfg(all(windows, target_arch = "x86_64"))]
mod desktop;

#[cfg(all(windows, target_arch = "x86_64"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    desktop::run()
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
fn main() -> std::io::Result<()> {
    Err(std::io::Error::other(
        "Owned desktop acceptance requires Windows x64.",
    ))
}
