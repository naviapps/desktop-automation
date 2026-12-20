#![cfg_attr(
    all(windows, target_arch = "x86_64", not(test)),
    windows_subsystem = "windows"
)]

#[cfg(any(all(windows, target_arch = "x86_64"), test))]
mod receipt;

#[cfg(all(windows, target_arch = "x86_64"))]
mod desktop;

#[cfg(all(windows, target_arch = "x86_64"))]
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

#[cfg(not(all(windows, target_arch = "x86_64")))]
fn main() -> std::io::Result<()> {
    Err(std::io::Error::other(
        "The owned application fixture requires Windows x64.",
    ))
}
