//! The icons of programs, from their own files.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use eframe::egui::{ColorImage, Context, TextureHandle, TextureId, TextureOptions};

use crate::app::Repaint;

/// In pixels. The map shows them at up to 40 points.
#[cfg(windows)]
const SIZE: u32 = 48;

/// Loads each icon once, in a thread of its own because files can be slow.
pub struct Icons {
    /// `None` if there is none, or if it is not loaded yet.
    known: HashMap<PathBuf, Option<TextureHandle>>,
    wanted: Sender<PathBuf>,
    loaded: Receiver<(PathBuf, ColorImage)>,
}

impl Icons {
    pub fn new(repaint: Repaint) -> Self {
        let (wanted, requests) = channel::<PathBuf>();
        let (results, loaded) = channel();
        // It ends together with `wanted`.
        thread::spawn(move || {
            for path in requests {
                if let Some(image) = load(&path) {
                    let _ = results.send((path, image));
                    repaint();
                }
            }
        });
        Self {
            known: HashMap::new(),
            wanted,
            loaded,
        }
    }

    pub fn get(&mut self, context: &Context, path: &Path) -> Option<TextureId> {
        for (path, image) in self.loaded.try_iter() {
            let name = path.to_string_lossy();
            let texture = context.load_texture(name, image, TextureOptions::LINEAR);
            self.known.insert(path, Some(texture));
        }
        if let Some(icon) = self.known.get(path) {
            return icon.as_ref().map(TextureHandle::id);
        }
        self.known.insert(path.to_owned(), None);
        let _ = self.wanted.send(path.to_owned());
        None
    }
}

#[cfg(not(windows))]
fn load(_: &Path) -> Option<ColorImage> {
    None
}

#[cfg(windows)]
fn load(path: &Path) -> Option<ColorImage> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;

    use windows_sys::Win32::UI::Shell::SHDefExtractIconW;
    use windows_sys::Win32::UI::WindowsAndMessaging::DestroyIcon;

    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut icon = null_mut();
    // SAFETY: the path ends with a zero, `icon` is valid for writing, and the
    // small icon is optional.
    let result = unsafe { SHDefExtractIconW(path.as_ptr(), 0, 0, &mut icon, null_mut(), SIZE) };
    if result != 0 || icon.is_null() {
        return None;
    }
    let image = pixels(icon);
    // SAFETY: the icon was created above and is not used anymore.
    unsafe { DestroyIcon(icon) };
    image
}

#[cfg(windows)]
fn pixels(icon: windows_sys::Win32::UI::WindowsAndMessaging::HICON) -> Option<ColorImage> {
    use windows_sys::Win32::Graphics::Gdi::DeleteObject;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetIconInfo, ICONINFO};

    // SAFETY: all fields may be zero.
    let mut info: ICONINFO = unsafe { std::mem::zeroed() };
    // SAFETY: `icon` is valid, and so is `info` for writing.
    if unsafe { GetIconInfo(icon, &mut info) } == 0 {
        return None;
    }
    let color = bitmap(info.hbmColor);
    let mask = bitmap(info.hbmMask);
    for bitmap in [info.hbmColor, info.hbmMask] {
        // SAFETY: `GetIconInfo` made these for the caller, or left them empty,
        // which is only an error without consequences.
        unsafe { DeleteObject(bitmap) };
    }
    let (size, mut pixels) = color?;
    // Old icons have no transparency of their own, only a mask.
    if pixels.iter().all(|pixel| pixel[3] == 0) {
        let (_, mask) = mask.filter(|(mask_size, _)| *mask_size == size)?;
        for (pixel, mask) in pixels.iter_mut().zip(mask) {
            pixel[3] = if mask[0] == 0 { 255 } else { 0 };
        }
    }
    for pixel in &mut pixels {
        // Windows begins with blue.
        pixel.swap(0, 2);
    }
    Some(ColorImage::from_rgba_unmultiplied(
        size,
        pixels.as_flattened(),
    ))
}

/// The width, the height and the pixels, from the top.
#[cfg(windows)]
fn bitmap(
    handle: windows_sys::Win32::Graphics::Gdi::HBITMAP,
) -> Option<([usize; 2], Vec<[u8; 4]>)> {
    use std::mem::{size_of, zeroed};
    use std::ptr::null_mut;

    use windows_sys::Win32::Graphics::Gdi::{
        BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, GetDC, GetDIBits, GetObjectW,
        ReleaseDC,
    };

    if handle.is_null() {
        return None;
    }
    // SAFETY: all fields may be zero.
    let mut about: BITMAP = unsafe { zeroed() };
    let length = size_of::<BITMAP>() as i32;
    // SAFETY: `about` is valid for writing `length` bytes.
    if unsafe { GetObjectW(handle, length, (&raw mut about).cast()) } == 0 {
        return None;
    }
    let (width, height) = (about.bmWidth, about.bmHeight);
    if !(1..=256).contains(&width) || !(1..=256).contains(&height) {
        return None;
    }

    // SAFETY: all fields may be zero, which also means no compression.
    let mut format: BITMAPINFO = unsafe { zeroed() };
    format.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    format.bmiHeader.biWidth = width;
    // Negative to begin at the top.
    format.bmiHeader.biHeight = -height;
    format.bmiHeader.biPlanes = 1;
    format.bmiHeader.biBitCount = 32;
    let mut pixels = vec![[0; 4]; width as usize * height as usize];
    // SAFETY: the one for the whole screen always exists.
    let screen = unsafe { GetDC(null_mut()) };
    // SAFETY: `pixels` has room for `height` lines in this format.
    let lines = unsafe {
        GetDIBits(
            screen,
            handle,
            0,
            height as u32,
            pixels.as_mut_ptr().cast(),
            &mut format,
            DIB_RGB_COLORS,
        )
    };
    // SAFETY: it comes from `GetDC` and is not used anymore.
    unsafe { ReleaseDC(null_mut(), screen) };
    (lines == height).then_some(([width as usize, height as usize], pixels))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn programs_have_icons() {
        let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let icon = load(&windows.join("explorer.exe")).unwrap();
        assert_eq!(icon.size, [SIZE as usize; 2]);
        let is_visible = |pixel: &&eframe::egui::Color32| pixel.a() > 200;
        let visible = icon.pixels.iter().filter(is_visible).count();
        // It has a shape, and is not only a square.
        assert!(visible > 200 && visible < icon.pixels.len(), "{visible}");

        assert!(load(&windows.join("no such program.exe")).is_none());
    }
}
