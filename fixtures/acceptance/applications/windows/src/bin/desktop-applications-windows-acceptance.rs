#[cfg(all(windows, target_arch = "x86_64"))]
#[path = "../acceptance.rs"]
mod acceptance;

#[cfg(all(windows, target_arch = "x86_64"))]
fn main() -> std::io::Result<()> {
    acceptance::run()
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
fn main() -> std::io::Result<()> {
    Err(std::io::Error::other(
        "Owned acceptance requires Windows x64.",
    ))
}
