#[cfg(windows)]
mod acceptance;

#[cfg(windows)]
fn main() -> std::io::Result<()> {
    acceptance::run()
}

#[cfg(not(windows))]
fn main() -> std::io::Result<()> {
    Err(std::io::Error::other("Owned acceptance requires Windows."))
}
