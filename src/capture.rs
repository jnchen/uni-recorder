//! Desktop screenshots attached to recorded steps.
//!
//! Each step stores a full-desktop image with the target element outlined, and
//! a crop of that element when its bounds are known.

use crate::model::{Bounds, Step};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub origin_x: i32,
    pub origin_y: i32,
    pub pixels: Vec<u8>,
}

pub fn attach_step_images(step: &mut Step) {
    let Some(image) = capture_desktop() else {
        return;
    };
    let dir = capture_dir();
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let stem = step.id.to_string();
    let mut marked = image.clone();
    if let Some(bounds) = step.target.bounds {
        draw_marker(&mut marked, bounds);
        if let Some(crop) = crop_bounds(&image, bounds) {
            let path = dir.join(format!("{stem}-element.png"));
            if write_png(&path, &crop).is_ok() {
                step.element_image = Some(path.to_string_lossy().into_owned());
            }
        }
    }
    let path = dir.join(format!("{stem}-desktop.png"));
    if write_png(&path, &marked).is_ok() {
        step.screenshot = Some(path.to_string_lossy().into_owned());
    }
}

fn capture_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("uni-recorder")
        .join("captures")
}

fn draw_marker(image: &mut RgbaImage, bounds: Bounds) {
    let left = bounds.x - image.origin_x;
    let top = bounds.y - image.origin_y;
    let right = left + bounds.width;
    let bottom = top + bounds.height;
    let color = [37u8, 99, 235, 255];
    for t in 0..3 {
        stroke_rect(image, left - t, top - t, right + t, bottom + t, color);
    }
}

fn stroke_rect(image: &mut RgbaImage, left: i32, top: i32, right: i32, bottom: i32, color: [u8; 4]) {
    if right <= left || bottom <= top {
        return;
    }
    for x in left..=right {
        put(image, x, top, color);
        put(image, x, bottom, color);
    }
    for y in top..=bottom {
        put(image, left, y, color);
        put(image, right, y, color);
    }
}

fn put(image: &mut RgbaImage, x: i32, y: i32, color: [u8; 4]) {
    if x < 0 || y < 0 || x >= image.width as i32 || y >= image.height as i32 {
        return;
    }
    let i = ((y as u32 * image.width + x as u32) * 4) as usize;
    if i + 3 < image.pixels.len() {
        image.pixels[i..i + 4].copy_from_slice(&color);
    }
}

fn crop_bounds(image: &RgbaImage, bounds: Bounds) -> Option<RgbaImage> {
    let pad = 8;
    let left = (bounds.x - image.origin_x - pad).max(0);
    let top = (bounds.y - image.origin_y - pad).max(0);
    let right = (bounds.x - image.origin_x + bounds.width + pad).min(image.width as i32);
    let bottom = (bounds.y - image.origin_y + bounds.height + pad).min(image.height as i32);
    if right - left < 2 || bottom - top < 2 {
        return None;
    }
    let width = (right - left) as u32;
    let height = (bottom - top) as u32;
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    for y in 0..height {
        let src = (((top as u32 + y) * image.width + left as u32) * 4) as usize;
        let dst = (y * width * 4) as usize;
        let len = (width * 4) as usize;
        pixels[dst..dst + len].copy_from_slice(&image.pixels[src..src + len]);
    }
    Some(RgbaImage {
        width,
        height,
        origin_x: image.origin_x + left,
        origin_y: image.origin_y + top,
        pixels,
    })
}

pub fn write_png(path: &Path, image: &RgbaImage) -> anyhow::Result<()> {
    let file = fs::File::create(path)?;
    let mut encoder = png::Encoder::new(file, image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&image.pixels)?;
    Ok(())
}

pub fn copy_step_images(step: &mut Step, directory: &Path) {
    step.screenshot = copy_one(step.screenshot.as_deref(), directory);
    step.element_image = copy_one(step.element_image.as_deref(), directory);
}

fn copy_one(path: Option<&str>, directory: &Path) -> Option<String> {
    let path = path?;
    let source = Path::new(path);
    let name = source.file_name()?;
    let dest = directory.join(name);
    if source != dest {
        let _ = fs::copy(source, &dest);
    }
    Some(name.to_string_lossy().into_owned())
}

#[cfg(windows)]
fn capture_desktop() -> Option<RgbaImage> {
    unsafe { capture_windows() }
}

#[cfg(windows)]
unsafe fn capture_windows() -> Option<RgbaImage> {
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        HGDIOBJ, SRCCOPY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };

    let origin_x = GetSystemMetrics(SM_XVIRTUALSCREEN);
    let origin_y = GetSystemMetrics(SM_YVIRTUALSCREEN);
    let width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
    let height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
    if width <= 0 || height <= 0 {
        return None;
    }
    let screen = GetDC(None);
    if screen.is_invalid() {
        return None;
    }
    let memory = CreateCompatibleDC(Some(screen));
    let bitmap = CreateCompatibleBitmap(screen, width, height);
    let previous = SelectObject(memory, HGDIOBJ(bitmap.0));
    let copied = BitBlt(memory, 0, 0, width, height, Some(screen), origin_x, origin_y, SRCCOPY).is_ok();
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bgra = vec![0u8; (width * height * 4) as usize];
    let lines = if copied {
        GetDIBits(
            memory,
            bitmap,
            0,
            height as u32,
            Some(bgra.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        )
    } else {
        0
    };
    SelectObject(memory, previous);
    let _ = DeleteObject(HGDIOBJ(bitmap.0));
    let _ = DeleteDC(memory);
    ReleaseDC(None, screen);
    if lines == 0 {
        return None;
    }
    for pixel in bgra.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    Some(RgbaImage {
        width: width as u32,
        height: height as u32,
        origin_x,
        origin_y,
        pixels: bgra,
    })
}

#[cfg(target_os = "linux")]
fn capture_desktop() -> Option<RgbaImage> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, ImageFormat};

    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let screen = &conn.setup().roots[screen_num];
    let width = screen.width_in_pixels;
    let height = screen.height_in_pixels;
    let reply = conn
        .get_image(
            ImageFormat::Z_PIXMAP,
            screen.root,
            0,
            0,
            width,
            height,
            u32::MAX,
        )
        .ok()?
        .reply()
        .ok()?;
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for chunk in reply.data.chunks_exact(4) {
        // X11 ZPixmap on little-endian is usually BGRA.
        pixels.extend_from_slice(&[chunk[2], chunk[1], chunk[0], 255]);
    }
    if pixels.len() != width as usize * height as usize * 4 {
        return None;
    }
    Some(RgbaImage {
        width: width as u32,
        height: height as u32,
        origin_x: 0,
        origin_y: 0,
        pixels,
    })
}

#[cfg(target_os = "macos")]
fn capture_desktop() -> Option<RgbaImage> {
    let path = std::env::temp_dir().join(format!("uni-recorder-shot-{}.png", std::process::id()));
    let status = std::process::Command::new("screencapture")
        .args(["-x", "-t", "png"])
        .arg(&path)
        .status()
        .ok()?;
    if !status.success() {
        return None;
    }
    let image = read_png(&path);
    let _ = fs::remove_file(&path);
    image
}

#[cfg(target_os = "macos")]
fn read_png(path: &Path) -> Option<RgbaImage> {
    let file = fs::File::open(path).ok()?;
    let decoder = png::Decoder::new(std::io::BufReader::new(file));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let bytes = &buf[..info.buffer_size()];
    let mut pixels = Vec::with_capacity(info.width as usize * info.height as usize * 4);
    match info.color_type {
        png::ColorType::Rgba => pixels.extend_from_slice(bytes),
        png::ColorType::Rgb => {
            for chunk in bytes.chunks_exact(3) {
                pixels.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
        }
        _ => return None,
    }
    Some(RgbaImage {
        width: info.width,
        height: info.height,
        origin_x: 0,
        origin_y: 0,
        pixels,
    })
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn capture_desktop() -> Option<RgbaImage> {
    None
}
