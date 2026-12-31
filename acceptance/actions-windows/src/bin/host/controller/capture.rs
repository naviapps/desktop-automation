use super::{Context, Result, WindowIdentity, matches_window, require};
use desktop_actions_windows_acceptance::capture_bands;
use gdi_capture::CaptureSurface;
use std::{
    fs::File,
    io::BufWriter,
    path::Path,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::{Dwm::DwmFlush, Gdi::ClientToScreen},
    UI::{
        HiDpi::{
            DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            SetThreadDpiAwarenessContext,
        },
        WindowsAndMessaging::{
            GetSystemMetrics, GetWindowRect, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
            SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        },
    },
};

const MAXIMUM_PIXELS: i32 = 16 * 1024 * 1024;

#[derive(Clone, Copy)]
struct Bounds {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
}

pub(super) fn window(identity: WindowIdentity, path: &Path) -> Result<()> {
    window_pixels(identity, |bounds, pixels| write_png(path, bounds, pixels))
}

/// Called for failure diagnostics only when the runner owns the guest desktop.
pub(super) fn desktop(path: &Path) -> Result<()> {
    desktop_pixels(|bounds, pixels| write_png(path, bounds, pixels))
}

/// Exercise both capture paths without retaining the guest desktop image.
pub(super) fn verify_owned_target(context: &Context, identity: WindowIdentity) -> Result<()> {
    let _dpi = DpiScope::enter()?;
    require(
        matches_window(identity),
        "Owned capture window identity changed",
    )?;
    let hwnd = usize::try_from(identity.handle)? as HWND;
    let mut origin = POINT::default();
    require(
        unsafe { ClientToScreen(hwnd, &mut origin) } != 0,
        "Cannot locate the owned target's color bands",
    )?;
    let check_bands = |kind, bounds: Bounds, pixels: &[u8]| -> Result<Option<String>> {
        let width = usize::try_from(bounds.width)?;
        let x = origin.x - bounds.left + capture_bands::HEIGHT;
        for (index, [red, green, blue]) in capture_bands::COLORS.into_iter().enumerate() {
            let y = origin.y - bounds.top
                + (index as i32) * capture_bands::HEIGHT
                + capture_bands::HEIGHT / 2;
            require(
                (0..bounds.width).contains(&x) && (0..bounds.height).contains(&y),
                &format!("{kind} capture did not include the owned color bands"),
            )?;
            let offset = (usize::try_from(y)? * width + usize::try_from(x)?) * 4;
            if pixels.get(offset..offset + 4) != Some(&[red, green, blue, 255]) {
                return Ok(Some(format!(
                    "{kind} capture changed the owned color band at ({x}, {y})"
                )));
            }
        }
        Ok(None)
    };
    window_pixels(identity, |bounds, pixels| {
        if let Some(error) = check_bands("Window", bounds, pixels)? {
            return Err(error.into());
        }
        Ok(())
    })?;
    // DwmFlush can present a frame from the window's opening animation.
    // Wait only for the exact test colors; GDI and ownership errors are fatal.
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        context.require_foreground(identity)?;
        require(
            unsafe { DwmFlush() } >= 0,
            "Cannot synchronize the owned desktop",
        )?;
        let Some(error) = desktop_pixels(|bounds, pixels| check_bands("Desktop", bounds, pixels))?
        else {
            return Ok(());
        };
        if Instant::now() >= deadline {
            return Err(error.into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn window_pixels(
    identity: WindowIdentity,
    output: impl FnOnce(Bounds, &[u8]) -> Result<()>,
) -> Result<()> {
    let _dpi = DpiScope::enter()?;
    let hwnd = usize::try_from(identity.handle)? as HWND;
    require(
        matches_window(identity),
        "Owned capture window identity changed",
    )?;
    let mut rect = RECT::default();
    require(
        unsafe { GetWindowRect(hwnd, &mut rect) } != 0,
        "Cannot measure the owned input target",
    )?;
    let width = rect
        .right
        .checked_sub(rect.left)
        .ok_or("Invalid capture width")?;
    let height = rect
        .bottom
        .checked_sub(rect.top)
        .ok_or("Invalid capture height")?;
    let bounds = Bounds {
        left: rect.left,
        top: rect.top,
        width,
        height,
    };
    capture(bounds, output, |surface| {
        require(
            matches_window(identity),
            "Owned capture window identity changed",
        )?;
        // The owned target paints synchronously and neither retains the DC
        // nor replaces or frees any capture objects.
        let pixels = unsafe { surface.print_window(hwnd) }
            .map_err(|error| format!("Owned input target capture failed: {error}"))?;
        require(
            matches_window(identity),
            "Owned capture window identity changed",
        )?;
        Ok(pixels)
    })
}

fn desktop_pixels<T>(output: impl FnOnce(Bounds, &[u8]) -> Result<T>) -> Result<T> {
    let _dpi = DpiScope::enter()?;
    let (left, top, width, height) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    let bounds = Bounds {
        left,
        top,
        width,
        height,
    };
    capture(bounds, output, |surface| {
        surface
            .copy_desktop(left, top)
            .map_err(|error| format!("Owned desktop capture failed: {error}").into())
    })
}

fn capture<T>(
    bounds: Bounds,
    output: impl FnOnce(Bounds, &[u8]) -> Result<T>,
    draw: impl FnOnce(&mut CaptureSurface) -> Result<&mut [u8]>,
) -> Result<T> {
    let Bounds { width, height, .. } = bounds;
    require(width > 0 && height > 0, "Invalid capture dimensions")?;
    width
        .checked_mul(height)
        .filter(|&pixels| pixels <= MAXIMUM_PIXELS)
        .ok_or("Capture exceeds the pixel limit")?;
    let mut surface = CaptureSurface::new(width, height)?;
    let pixels = draw(&mut surface)?;
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    output(bounds, pixels)
}

fn write_png(path: &Path, bounds: Bounds, pixels: &[u8]) -> Result<()> {
    let mut encoder = png::Encoder::new(
        BufWriter::new(File::create_new(path)?),
        u32::try_from(bounds.width)?,
        u32::try_from(bounds.height)?,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(pixels)?;
    writer.finish()?;
    Ok(())
}

struct DpiScope(DPI_AWARENESS_CONTEXT);

impl DpiScope {
    fn enter() -> Result<Self> {
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        require(!previous.is_null(), "Cannot scope capture DPI")?;
        Ok(Self(previous))
    }
}

impl Drop for DpiScope {
    fn drop(&mut self) {
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}
