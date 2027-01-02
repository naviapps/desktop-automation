#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(any(windows, test))]
mod receipt;

#[cfg(windows)]
mod desktop;

#[cfg(windows)]
fn main() -> std::io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let (Some(receipt), Some(mode), None) = (args.next(), args.next(), args.next()) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Expected an owned receipt path and close mode.",
        ));
    };
    desktop::run(receipt.into(), mode == "refuse")
}

#[cfg(not(windows))]
fn main() -> std::io::Result<()> {
    Err(std::io::Error::other(
        "The owned application fixture requires Windows.",
    ))
}
