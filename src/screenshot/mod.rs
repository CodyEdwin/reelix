//! Screenshot capture, cropping, PNG/JPEG export and clipboard integration.
//!
//! On X11 screenshots are read directly from the root window with `x11rb`
//! (`GetImage`), requiring no external tool besides FFmpeg for video. On
//! Wayland, Reelix delegates to the installed desktop helper (`grim`,
//! `gnome-screenshot` or `spectacle`).

use std::borrow::Cow;
use std::fs;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder, Rgba, RgbaImage};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat};
use x11rb::rust_connection::RustConnection;

use crate::config::ScreenshotFormat;
use crate::environment::{Environment, ScreenshotBackend};
use crate::geometry::Rect;
use crate::util;

/// A screenshot payload plus the backend that produced it.
#[derive(Clone, Debug)]
pub struct Capture {
    pub image: RgbaImage,
    pub backend: ScreenshotBackend,
}

/// Capture the full screen (or a region of it) using the backend appropriate
/// for `env`.
pub fn capture(env: &Environment, region: Option<Rect>) -> Result<Capture, String> {
    let backend = env.screenshot_backend();
    let image = match backend {
        ScreenshotBackend::X11Native => {
            let full = capture_x11()?;
            match region {
                Some(rect) => crop_image(&full, rect)?,
                None => full,
            }
        }
        ScreenshotBackend::WaylandGrim => capture_grim(env, region)?,
        ScreenshotBackend::WaylandGnome => {
            let helper = env
                .helpers
                .path("gnome-screenshot")
                .ok_or_else(|| "gnome-screenshot is not installed".to_string())?;
            let full = capture_helper_to_image(helper, &["-f"])?;
            match region {
                Some(rect) => crop_image(&full, rect)?,
                None => full,
            }
        }
        ScreenshotBackend::WaylandSpectacle => {
            let helper = env
                .helpers
                .path("spectacle")
                .ok_or_else(|| "spectacle is not installed".to_string())?;
            let full = capture_spectacle(helper)?;
            match region {
                Some(rect) => crop_image(&full, rect)?,
                None => full,
            }
        }
        ScreenshotBackend::Unsupported => {
            return Err(
                "no screenshot backend is available for this session — run `reelix doctor` for details"
                    .to_string(),
            );
        }
    };
    if image.width() == 0 || image.height() == 0 {
        return Err("screenshot backend returned an empty image".to_string());
    }
    Ok(Capture { image, backend })
}

/// Capture the current X11 root window as RGBA. Pure Rust via `x11rb`.
pub fn capture_x11() -> Result<RgbaImage, String> {
    let (conn, screen_num) =
        x11rb::connect(None).map_err(|e| format!("cannot connect to X11 display: {e}"))?;
    let screen = conn
        .setup()
        .roots
        .get(screen_num)
        .cloned()
        .ok_or_else(|| "X11 screen number is out of range".to_string())?;
    let geom = conn
        .get_geometry(screen.root)
        .map_err(|e| format!("X11 get_geometry failed: {e}"))?
        .reply()
        .map_err(|e| format!("X11 get_geometry reply failed: {e}"))?;
    let width = geom.width as u32;
    let height = geom.height as u32;
    if width == 0 || height == 0 {
        return Err("X11 root window has zero size".to_string());
    }
    let image = conn
        .get_image(
            ImageFormat::Z_PIXMAP,
            screen.root,
            0,
            0,
            geom.width,
            geom.height,
            !0,
        )
        .map_err(|e| format!("X11 get_image failed: {e}"))?
        .reply()
        .map_err(|e| format!("X11 get_image reply failed: {e}"))?;

    let bits_per_pixel = conn
        .setup()
        .pixmap_formats
        .iter()
        .find(|f| f.depth == screen.root_depth)
        .map(|f| f.bits_per_pixel)
        .ok_or_else(|| format!("no X11 pixmap format for root depth {}", screen.root_depth))?;
    let scanline_pad = conn
        .setup()
        .pixmap_formats
        .iter()
        .find(|f| f.depth == screen.root_depth)
        .map(|f| f.scanline_pad)
        .unwrap_or(32);
    let visual = screen
        .allowed_depths
        .iter()
        .flat_map(|d| d.visuals.iter())
        .find(|v| v.visual_id == screen.root_visual)
        .ok_or_else(|| "cannot find the root window visual".to_string())?;
    let lsb_first = conn.setup().image_byte_order == x11rb::protocol::xproto::ImageOrder::LSB_FIRST;
    let masks = PixelMasks {
        red: visual.red_mask,
        green: visual.green_mask,
        blue: visual.blue_mask,
    };
    raw_to_rgba(
        &image.data,
        width,
        height,
        bits_per_pixel,
        scanline_pad,
        lsb_first,
        masks,
    )
}

/// RGB channel masks for an X11 visual.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelMasks {
    pub red: u32,
    pub green: u32,
    pub blue: u32,
}

/// Convert an X11 ZPixmap buffer into RGBA using the visual's channel masks.
/// Supports 16, 24 and 32 bits per pixel in either byte order.
pub fn raw_to_rgba(
    data: &[u8],
    width: u32,
    height: u32,
    bits_per_pixel: u8,
    scanline_pad: u8,
    lsb_first: bool,
    masks: PixelMasks,
) -> Result<RgbaImage, String> {
    let bytes_per_pixel = match bits_per_pixel {
        16 => 2usize,
        24 => 3,
        32 => 4,
        other => return Err(format!("unsupported X11 pixel size: {other} bits per pixel")),
    };
    let pad = scanline_pad.max(8) as usize;
    let row_bits = width as usize * bits_per_pixel as usize;
    let stride = row_bits.div_ceil(pad) * pad / 8;
    let needed = stride
        .checked_mul(height as usize)
        .ok_or_else(|| "X11 image dimensions overflow".to_string())?;
    if data.len() < needed {
        return Err(format!(
            "X11 image buffer is too small: {} bytes, expected at least {needed}",
            data.len()
        ));
    }
    let mut out = vec![0u8; width as usize * height as usize * 4];
    for y in 0..height as usize {
        let row = &data[y * stride..y * stride + stride];
        for x in 0..width as usize {
            let offset = x * bytes_per_pixel;
            let pixel: u32 = match bits_per_pixel {
                32 => {
                    let bytes = [row[offset], row[offset + 1], row[offset + 2], row[offset + 3]];
                    if lsb_first {
                        u32::from_le_bytes(bytes)
                    } else {
                        u32::from_be_bytes(bytes)
                    }
                }
                24 => {
                    let bytes = [row[offset], row[offset + 1], row[offset + 2]];
                    if lsb_first {
                        u32::from(bytes[0]) | (u32::from(bytes[1]) << 8) | (u32::from(bytes[2]) << 16)
                    } else {
                        (u32::from(bytes[0]) << 16) | (u32::from(bytes[1]) << 8) | u32::from(bytes[2])
                    }
                }
                16 => {
                    let bytes = [row[offset], row[offset + 1]];
                    if lsb_first {
                        u32::from(u16::from_le_bytes(bytes))
                    } else {
                        u32::from(u16::from_be_bytes(bytes))
                    }
                }
                _ => unreachable!(),
            };
            let out_offset = (y * width as usize + x) * 4;
            out[out_offset] = extract_channel(pixel, masks.red);
            out[out_offset + 1] = extract_channel(pixel, masks.green);
            out[out_offset + 2] = extract_channel(pixel, masks.blue);
            out[out_offset + 3] = 255;
        }
    }
    RgbaImage::from_raw(width, height, out).ok_or_else(|| "could not build screenshot image".to_string())
}

fn extract_channel(pixel: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let bits = mask.count_ones();
    let max = (1u64 << bits) - 1;
    let value = (u64::from(pixel) & u64::from(mask)) >> shift;
    ((value * 255 + max / 2) / max) as u8
}

/// Crop a rectangle out of an RGBA image. The rectangle must lie fully inside
/// the image; out-of-bounds requests are rejected rather than silently clamped.
pub fn crop_image(image: &RgbaImage, rect: Rect) -> Result<RgbaImage, String> {
    if rect.is_empty() {
        return Err("crop region has zero width or height".to_string());
    }
    let (w, h) = (image.width(), image.height());
    if rect.x < 0 || rect.y < 0 || rect.right() > w as i32 || rect.bottom() > h as i32 {
        return Err(format!(
            "region {rect} lies outside the {w}x{h} screen (x 0..{w}, y 0..{h})"
        ));
    }
    Ok(image::imageops::crop_imm(image, rect.x as u32, rect.y as u32, rect.width, rect.height).to_image())
}

/// A timestamped, collision-free default screenshot path inside `dir`.
pub fn default_screenshot_path(dir: &Path, format: ScreenshotFormat) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| format!("cannot create screenshot folder {}: {e}", dir.display()))?;
    let stem = format!("reelix-{}", util::file_stamp());
    Ok(util::unique_path(dir, &stem, format.extension()))
}

/// Save an RGBA image as PNG or JPEG. Writes to a temporary sibling and renames
/// so an interrupted save never leaves a half-written screenshot at `path`.
pub fn save_image(
    image: &RgbaImage,
    path: &Path,
    format: ScreenshotFormat,
    jpeg_quality: u8,
) -> Result<(), String> {
    if image.width() == 0 || image.height() == 0 {
        return Err("cannot save an empty image".to_string());
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    fs::create_dir_all(&parent).map_err(|e| format!("cannot create folder {}: {e}", parent.display()))?;
    let file_name = path
        .file_name()
        .ok_or_else(|| format!("invalid output path {}", path.display()))?
        .to_string_lossy();
    let tmp = parent.join(format!(".{file_name}.{}.tmp", std::process::id()));
    let write_result = (|| -> Result<(), String> {
        let file = fs::File::create(&tmp).map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
        let mut writer = BufWriter::new(file);
        match format {
            ScreenshotFormat::Png => {
                let encoder =
                    PngEncoder::new_with_quality(&mut writer, CompressionType::Default, FilterType::Adaptive);
                encoder
                    .write_image(
                        image.as_raw(),
                        image.width(),
                        image.height(),
                        ExtendedColorType::Rgba8,
                    )
                    .map_err(|e| format!("PNG encoding failed: {e}"))?;
            }
            ScreenshotFormat::Jpeg => {
                let quality = jpeg_quality.clamp(40, 100);
                let rgb = image::DynamicImage::ImageRgba8(image.clone()).to_rgb8();
                let mut encoder = JpegEncoder::new_with_quality(&mut writer, quality);
                encoder
                    .encode(rgb.as_raw(), rgb.width(), rgb.height(), ExtendedColorType::Rgb8)
                    .map_err(|e| format!("JPEG encoding failed: {e}"))?;
            }
        }
        use std::io::Write as _;
        writer
            .flush()
            .map_err(|e| format!("cannot flush {}: {e}", tmp.display()))?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("cannot move screenshot into {}: {e}", path.display())
    })
}

/// Determine the export format from a file extension (defaults to PNG).
pub fn format_from_path(path: &Path) -> ScreenshotFormat {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg") | Some("jpeg") => ScreenshotFormat::Jpeg,
        _ => ScreenshotFormat::Png,
    }
}

/// Load a PNG/JPEG from disk as RGBA.
pub fn load_image(path: &Path) -> Result<RgbaImage, String> {
    let image = image::open(path).map_err(|e| format!("cannot open image {}: {e}", path.display()))?;
    Ok(image.to_rgba8())
}

/// Keeps the arboard X11 clipboard server alive for the GUI process. Dropping
/// the last `Clipboard` handle destroys the selection window, so the keeper
/// must stay in memory until the next copy replaces it.
static CLIPBOARD_KEEPER: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);

/// Put an image on the desktop clipboard and keep serving it while the GUI is
/// alive. A short initial wait lets a clipboard manager request ownership.
pub fn copy_to_clipboard(image: &RgbaImage) -> Result<(), String> {
    use arboard::SetExtLinux as _;
    let mut clipboard = arboard::Clipboard::new().map_err(|e| format!("clipboard unavailable: {e}"))?;
    let data = arboard::ImageData {
        width: image.width() as usize,
        height: image.height() as usize,
        bytes: Cow::Borrowed(image.as_raw().as_slice()),
    };
    clipboard
        .set()
        .wait_until(Instant::now() + Duration::from_millis(220))
        .image(data)
        .map_err(|e| format!("clipboard copy failed: {e}"))?;
    // Replacing the keeper happens after the new handle exists, so the old
    // handle is never the last owner and the shared server stays alive.
    *CLIPBOARD_KEEPER.lock().unwrap_or_else(|e| e.into_inner()) = Some(clipboard);
    Ok(())
}

/// Copy an image to the clipboard for a short-lived CLI process by spawning a
/// hidden `reelix __clipboard <png>` helper. The helper serves the selection
/// until another application takes clipboard ownership, then exits.
pub fn copy_to_clipboard_daemon(image: &RgbaImage) -> Result<(), String> {
    let path = util::temp_path("clipboard", "png");
    save_image(image, &path, ScreenshotFormat::Png, 100)?;
    let exe = std::env::current_exe().map_err(|e| format!("cannot locate reelix executable: {e}"))?;
    match Command::new(exe)
        .arg("__clipboard")
        .arg(&path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(_) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&path);
            Err(format!("cannot start clipboard helper: {err}"))
        }
    }
}

/// Hidden helper entry point: serve a PNG on the clipboard until replaced.
pub fn serve_clipboard_file(path: &Path) -> Result<(), String> {
    let image = load_image(path)?;
    let _ = fs::remove_file(path);
    use arboard::SetExtLinux as _;
    let mut clipboard = arboard::Clipboard::new().map_err(|e| format!("clipboard unavailable: {e}"))?;
    let data = arboard::ImageData {
        width: image.width() as usize,
        height: image.height() as usize,
        bytes: Cow::Owned(image.into_raw()),
    };
    clipboard
        .set()
        .wait()
        .image(data)
        .map_err(|e| format!("clipboard helper failed: {e}"))
}

fn capture_grim(env: &Environment, region: Option<Rect>) -> Result<RgbaImage, String> {
    let grim = env
        .helpers
        .path("grim")
        .ok_or_else(|| "grim is not installed".to_string())?;
    let path = util::temp_path("grim", "png");
    let mut command = Command::new(grim);
    if let Some(rect) = region {
        command
            .arg("-g")
            .arg(format!("{},{} {}x{}", rect.x, rect.y, rect.width, rect.height));
    }
    command.arg(&path);
    run_helper(&mut command, "grim")?;
    let image = load_image(&path);
    let _ = fs::remove_file(&path);
    image
}

fn capture_spectacle(helper: &Path) -> Result<RgbaImage, String> {
    let path = util::temp_path("spectacle", "png");
    let mut command = Command::new(helper);
    command.args(["-b", "-n", "-f", "-o"]).arg(&path);
    let result = run_helper(&mut command, "spectacle");
    if let Err(err) = result {
        let _ = fs::remove_file(&path);
        return Err(err);
    }
    let image = load_image(&path);
    let _ = fs::remove_file(&path);
    image
}

fn capture_helper_to_image(helper: &Path, prefix_args: &[&str]) -> Result<RgbaImage, String> {
    let path = util::temp_path("helper-shot", "png");
    let mut command = Command::new(helper);
    command.args(prefix_args).arg(&path);
    let result = run_helper(&mut command, &helper.to_string_lossy());
    if let Err(err) = result {
        let _ = fs::remove_file(&path);
        return Err(err);
    }
    let image = load_image(&path);
    let _ = fs::remove_file(&path);
    image
}

fn run_helper(command: &mut Command, name: &str) -> Result<(), String> {
    let output = command
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("cannot run {name}: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if !stderr.trim().is_empty() { stderr } else { stdout };
        Err(format!(
            "{name} failed ({}): {}",
            output.status,
            util::truncate_chars(detail.trim(), 300)
        ))
    }
}

/// Exposed for tests and the picker: the raw root image dimensions.
pub fn x11_screen_size() -> Result<(u32, u32), String> {
    let (conn, screen_num) = connect_x11()?;
    let screen = conn
        .setup()
        .roots
        .get(screen_num)
        .cloned()
        .ok_or_else(|| "X11 screen number is out of range".to_string())?;
    let geom = conn
        .get_geometry(screen.root)
        .map_err(|e| format!("X11 get_geometry failed: {e}"))?
        .reply()
        .map_err(|e| format!("X11 get_geometry reply failed: {e}"))?;
    Ok((geom.width as u32, geom.height as u32))
}

fn connect_x11() -> Result<(RustConnection, usize), String> {
    x11rb::connect(None).map_err(|e| format!("cannot connect to X11 display: {e}"))
}

/// Create a tiny solid test image (used by tests and previews).
pub fn solid_image(width: u32, height: u32, rgba: [u8; 4]) -> RgbaImage {
    RgbaImage::from_pixel(width, height, Rgba(rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bgrx_masks() -> PixelMasks {
        PixelMasks {
            red: 0x00ff_0000,
            green: 0x0000_ff00,
            blue: 0x0000_00ff,
        }
    }

    #[test]
    fn converts_bgrx_little_endian_rows() {
        // 2x2 pixels: blue-ish, red-ish / green-ish, white. Each pixel B,G,R,X.
        let data = [
            255, 0, 0, 0, 0, 0, 255, 0, // row 0
            0, 255, 0, 0, 255, 255, 255, 0, // row 1
        ];
        let img = raw_to_rgba(&data, 2, 2, 32, 32, true, bgrx_masks()).unwrap();
        assert_eq!(img.dimensions(), (2, 2));
        assert_eq!(img.get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert_eq!(img.get_pixel(1, 0).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(0, 1).0, [0, 255, 0, 255]);
        assert_eq!(img.get_pixel(1, 1).0, [255, 255, 255, 255]);
    }

    #[test]
    fn converts_24bpp_and_respects_row_padding() {
        // 1x2 image at 24bpp: each row is padded to 32 bits.
        let data = [10, 20, 30, 0, 40, 50, 60, 0];
        let img = raw_to_rgba(&data, 1, 2, 24, 32, true, bgrx_masks()).unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [30, 20, 10, 255]);
        assert_eq!(img.get_pixel(0, 1).0, [60, 50, 40, 255]);
    }

    #[test]
    fn converts_rgb565_16bpp() {
        // red = 0xF800, green = 0x07E0, blue = 0x001F
        let pixels: [u16; 3] = [0xF800, 0x07E0, 0x001F];
        let mut data = Vec::new();
        for p in pixels {
            data.extend_from_slice(&p.to_le_bytes());
        }
        let masks = PixelMasks {
            red: 0xF800,
            green: 0x07E0,
            blue: 0x001F,
        };
        let img = raw_to_rgba(&data, 3, 1, 16, 16, true, masks).unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(1, 0).0, [0, 255, 0, 255]);
        assert_eq!(img.get_pixel(2, 0).0, [0, 0, 255, 255]);
    }

    #[test]
    fn rejects_short_or_unsupported_buffers() {
        assert!(raw_to_rgba(&[0; 4], 2, 2, 32, 32, true, bgrx_masks()).is_err());
        assert!(raw_to_rgba(&[0; 8], 1, 1, 8, 8, true, bgrx_masks()).is_err());
    }

    #[test]
    fn crops_exact_pixels_and_rejects_out_of_bounds() {
        let mut img = RgbaImage::new(4, 4);
        for y in 0..4 {
            for x in 0..4 {
                img.put_pixel(x, y, Rgba([(x * 10) as u8, (y * 10) as u8, 7, 255]));
            }
        }
        let crop = crop_image(&img, Rect::new(1, 2, 2, 2)).unwrap();
        assert_eq!(crop.dimensions(), (2, 2));
        assert_eq!(crop.get_pixel(0, 0).0, [10, 20, 7, 255]);
        assert_eq!(crop.get_pixel(1, 1).0, [20, 30, 7, 255]);
        assert!(crop_image(&img, Rect::new(3, 3, 2, 1)).is_err());
        assert!(crop_image(&img, Rect::new(-1, 0, 2, 2)).is_err());
        assert!(crop_image(&img, Rect::new(0, 0, 0, 2)).is_err());
    }

    #[test]
    fn saves_and_reloads_png_and_jpeg() {
        let dir = std::env::temp_dir().join(format!("reelix-shot-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut img = solid_image(32, 24, [255, 0, 0, 255]);
        for x in 0..16 {
            for y in 0..24 {
                img.put_pixel(x, y, Rgba([0, 80, 200, 255]));
            }
        }
        let png = dir.join("shot.png");
        let jpg = dir.join("shot.jpg");
        save_image(&img, &png, ScreenshotFormat::Png, 92).unwrap();
        save_image(&img, &jpg, ScreenshotFormat::Jpeg, 90).unwrap();
        let loaded_png = load_image(&png).unwrap();
        assert_eq!(loaded_png.dimensions(), (32, 24));
        assert_eq!(loaded_png.get_pixel(4, 4).0, [0, 80, 200, 255]);
        assert_eq!(loaded_png.get_pixel(28, 20).0, [255, 0, 0, 255]);
        let loaded_jpg = load_image(&jpg).unwrap();
        assert_eq!(loaded_jpg.dimensions(), (32, 24));
        let px = loaded_jpg.get_pixel(4, 4).0;
        assert!(px[2] > 150 && px[0] < 60, "jpeg pixel unexpected: {px:?}");
        assert!(fs::metadata(&png).unwrap().len() > 50);
        assert!(fs::metadata(&jpg).unwrap().len() > 50);
        // No temporary files left behind.
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn format_detection_and_default_paths() {
        assert_eq!(format_from_path(Path::new("a.png")), ScreenshotFormat::Png);
        assert_eq!(format_from_path(Path::new("a.JPG")), ScreenshotFormat::Jpeg);
        assert_eq!(format_from_path(Path::new("a.jpeg")), ScreenshotFormat::Jpeg);
        assert_eq!(format_from_path(Path::new("a")), ScreenshotFormat::Png);
        let dir = std::env::temp_dir().join(format!("reelix-shot-path-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let first = default_screenshot_path(&dir, ScreenshotFormat::Png).unwrap();
        assert_eq!(first.extension().unwrap(), "png");
        assert!(
            first
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("reelix-")
        );
        fs::write(&first, b"x").unwrap();
        let second = default_screenshot_path(&dir, ScreenshotFormat::Png).unwrap();
        assert_ne!(first, second);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_to_unwritable_path_reports_error() {
        let img = solid_image(4, 4, [1, 2, 3, 255]);
        let err = save_image(
            &img,
            Path::new("/proc/reelix-nope/shot.png"),
            ScreenshotFormat::Png,
            90,
        )
        .unwrap_err();
        assert!(err.contains("cannot create folder"), "{err}");
    }

    #[test]
    fn real_x11_capture_produces_image_matching_root_size() {
        let env = Environment::detect();
        if env.session.display.is_none() || env.session.session_type != crate::environment::SessionType::X11 {
            return; // headless CI
        }
        let size = match x11_screen_size() {
            Ok(size) => size,
            Err(_) => return, // no reachable X server in this environment
        };
        let full = capture(&env, None).unwrap();
        assert_eq!(full.image.dimensions(), size);
        assert!(full.image.pixels().any(|p| p.0[3] == 255));
        // Region capture matches the requested geometry exactly.
        let region = Rect::new(10, 10, 120, 80);
        let cropped = capture(&env, Some(region)).unwrap();
        assert_eq!(cropped.image.dimensions(), (120, 80));
        let manual = crop_image(&full.image, region).unwrap();
        assert_eq!(cropped.image.as_raw(), manual.as_raw());
        // Out-of-bounds regions are rejected.
        assert!(capture(&env, Some(Rect::new(0, 0, size.0 + 10, 10))).is_err());
    }

    #[test]
    fn clipboard_set_and_get_round_trip_when_display_available() {
        let env = Environment::detect();
        if env.session.session_type != crate::environment::SessionType::X11 || env.session.display.is_none() {
            return;
        }
        let img = solid_image(8, 6, [12, 34, 56, 255]);
        if copy_to_clipboard(&img).is_err() {
            return; // clipboard subsystem unavailable (e.g. bare Xvfb)
        }
        let mut clipboard = arboard::Clipboard::new().unwrap();
        // Under heavy parallel load the X11 selection request can need a retry.
        let deadline = Instant::now() + Duration::from_secs(2);
        let got = loop {
            match clipboard.get_image() {
                Ok(image) => break image,
                Err(err) if Instant::now() < deadline => {
                    let _ = err;
                    std::thread::sleep(Duration::from_millis(40));
                }
                Err(err) => panic!("clipboard image was not readable: {err}"),
            }
        };
        assert_eq!((got.width, got.height), (8, 6));
        assert_eq!(&got.bytes[..4], &[12, 34, 56, 255]);
        let _ = clipboard.clear();
    }
}
