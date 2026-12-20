#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod staging;

#[cfg(target_os = "macos")]
fn main() -> macos::AcceptanceResult {
    objc2::rc::autoreleasepool(|_| {
        let arguments: Vec<_> = std::env::args_os().skip(1).collect();
        match arguments.as_slice() {
            [] => Ok(staging::run()?),
            [target, work] => macos::run(target.as_ref(), work.as_ref()),
            _ => Err("Run the owned acceptance Host without arguments".into()),
        }
    })
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("The owned acceptance fixture requires macOS");
    std::process::exit(1);
}
