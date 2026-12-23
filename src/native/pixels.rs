//! What a window really shows and where the mouse would go in it, for the
//! self-test's checks of the tab column, where the UI webview covers the
//! whole window behind the page: the window's picture as Windows composes it
//! (`PrintWindow`), single pixels of the screen, and the order and hit test
//! of its child windows. Built only with the `selftest` feature. It reads
//! only, moving neither the mouse nor the keyboard.
//!
//! Self-test checks: those of the suite vertical-tabs, which look at the
//! window through this; the two that hold it to account are
//! `vertical-tabs-page-is-never-covered-while-both-repaint` and
//! `vertical-tabs-capture-would-show-the-ui-over-the-page`.

use std::ffi::c_void;
use tao::platform::windows::WindowExtWindows;
use tao::window::Window;
use windows::Win32::Foundation::{E_UNEXPECTED, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLR_INVALID, ClientToScreen, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, GetPixel, HBITMAP, HDC, ReleaseDC, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PW_CLIENTONLY, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CWP_SKIPINVISIBLE, ChildWindowFromPointEx, GA_ROOT, GW_CHILD, GW_HWNDNEXT, GetAncestor, GetClientRect, GetWindow,
    IsChild, PW_RENDERFULLCONTENT, WindowFromPoint,
};
use windows::core::Error;
use wry::{WebView, WebViewExtWindows};

/// Red, green, blue.
pub type Rgb = (u8, u8, u8);

/// Largest side of a window taken, in physical pixels.
const SHOT_MAX: i32 = 8192;

/// A picture of a window's client area: BGRA rows from the top.
pub struct Shot {
    width: usize,
    height: usize,
    bgra: Vec<u8>,
}

impl Shot {
    /// The pixel at client point (`x`, `y`), if it is in the picture.
    pub fn at(&self, x: i32, y: i32) -> Option<Rgb> {
        let (x, y) = (usize::try_from(x).ok()?, usize::try_from(y).ok()?);
        if x >= self.width || y >= self.height {
            return None;
        }
        let p = self.bgra.get((y * self.width + x) * 4..)?.get(..3)?;
        Some((p[2], p[1], p[0]))
    }

    /// The picture as an RGB PNG, to look at.
    pub fn png(&self) -> Vec<u8> {
        let mut rows = Vec::with_capacity((self.width * 3 + 1) * self.height);
        for row in self.bgra.chunks_exact(self.width * 4) {
            rows.push(0); // no filter
            for p in row.as_chunks::<4>().0 {
                rows.extend_from_slice(&[p[2], p[1], p[0]]);
            }
        }
        let mut header = Vec::with_capacity(13);
        header.extend_from_slice(&(self.width as u32).to_be_bytes());
        header.extend_from_slice(&(self.height as u32).to_be_bytes());
        header.extend_from_slice(&[8, 2, 0, 0, 0]); // 8 bits, RGB
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        chunk(&mut out, b"IHDR", &header);
        chunk(&mut out, b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(&rows, 6));
        chunk(&mut out, b"IEND", &[]);
        out
    }
}

/// Appends a PNG chunk: length, kind, data, CRC of kind and data.
fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crate::crx::crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// A bitmap of ours, deleted when dropped.
struct Dib(HBITMAP);

impl Drop for Dib {
    fn drop(&mut self) {
        // SAFETY: the handle is the one `CreateDIBSection` gave, deleted once;
        // the DC it was selected into is gone (`window_shot` declares the DC
        // after the bitmap, so it is dropped first).
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}

/// A memory DC of ours, deleted when dropped.
struct MemDc(HDC);

impl Drop for MemDc {
    fn drop(&mut self) {
        // SAFETY: the handle is the one `CreateCompatibleDC` gave, deleted once.
        let _ = unsafe { DeleteDC(self.0) };
    }
}

fn handle(window: &Window) -> HWND {
    HWND(window.hwnd() as _)
}

/// The window's client area as Windows composes it, webviews included,
/// whatever covers the window on the screen.
pub fn window_shot(window: &Window) -> windows::core::Result<Shot> {
    let hwnd = handle(window);
    let mut client = RECT::default();
    // SAFETY: a window handle and an out parameter that is a local.
    unsafe { GetClientRect(hwnd, &mut client) }?;
    let (width, height) = (client.right, client.bottom);
    if !(1..=SHOT_MAX).contains(&width) || !(1..=SHOT_MAX).contains(&height) {
        return Err(Error::from_hresult(E_UNEXPECTED));
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // rows from the top
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    // SAFETY: `info` and `bits` are locals of the types the call reads and
    // writes; no DC is needed for `DIB_RGB_COLORS`, and no file mapping.
    let dib = Dib(unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) }?);
    // SAFETY: takes no handle: a memory DC of the screen's format.
    let dc = MemDc(unsafe { CreateCompatibleDC(None) });
    if dc.0.is_invalid() || bits.is_null() {
        return Err(Error::from_hresult(E_UNEXPECTED));
    }
    // SAFETY: both handles are live and ours, and the bitmap is selected into
    // no other DC.
    if unsafe { SelectObject(dc.0, dib.0.into()) }.is_invalid() {
        return Err(Error::from_hresult(E_UNEXPECTED));
    }
    // SAFETY: the window is alive (borrowed), and the DC holds a bitmap of
    // its client size.
    unsafe { PrintWindow(hwnd, dc.0, PRINT_WINDOW_FLAGS(PW_CLIENTONLY.0 | PW_RENDERFULLCONTENT)) }.ok()?;
    // SAFETY: takes nothing; finishes this thread's drawing before the bits
    // are read.
    let _ = unsafe { GdiFlush() };
    let (width, height) = (width as usize, height as usize);
    // SAFETY: a 32-bit DIB section of `width` by `height` holds exactly this
    // many bytes at `bits` (rows of 32-bit pixels need no padding), it lives
    // as long as `dib`, and nothing draws into it after the flush.
    let bgra = unsafe { std::slice::from_raw_parts(bits.cast::<u8>(), width * height * 4) }.to_vec();
    Ok(Shot { width, height, bgra })
}

/// What is on the screen at client point (`x`, `y`): the window the mouse
/// would go to there and the pixel. `None` where another window covers ours,
/// whose pixels are never read.
pub fn screen_at(window: &Window, x: i32, y: i32) -> Option<(HWND, Option<Rgb>)> {
    let hwnd = handle(window);
    let mut point = POINT { x, y };
    // SAFETY: a window handle and a local point, written in place.
    if !unsafe { ClientToScreen(hwnd, &mut point) }.as_bool() {
        return None;
    }
    // SAFETY: takes a point by value.
    let hit = unsafe { WindowFromPoint(point) };
    // SAFETY: takes a handle by value; one that is no window gives null.
    if unsafe { GetAncestor(hit, GA_ROOT) } != hwnd {
        return None;
    }
    // SAFETY: the screen's DC (no window), released below.
    let screen = unsafe { GetDC(None) };
    if screen.is_invalid() {
        return Some((hit, None));
    }
    // SAFETY: the DC is live.
    let color = unsafe { GetPixel(screen, point.x, point.y) }.0;
    // SAFETY: releases the DC `GetDC(None)` gave, once.
    unsafe { ReleaseDC(None, screen) };
    let rgb = (color != CLR_INVALID).then_some((color as u8, (color >> 8) as u8, (color >> 16) as u8));
    Some((hit, rgb))
}

/// The topmost visible child of the window at client point (`x`, `y`),
/// whatever covers the window itself; the window itself where there is none.
pub fn child_at(window: &Window, x: i32, y: i32) -> HWND {
    // SAFETY: a window handle and a point by value.
    unsafe { ChildWindowFromPointEx(handle(window), POINT { x, y }, CWP_SKIPINVISIBLE) }
}

/// The window's direct children, topmost first.
pub fn children(window: &Window) -> Vec<HWND> {
    let mut found = Vec::new();
    // SAFETY: takes a window handle by value.
    let mut next = unsafe { GetWindow(handle(window), GW_CHILD) };
    while let Ok(child) = next {
        if child.is_invalid() {
            break;
        }
        found.push(child);
        // SAFETY: takes a window handle by value; one that is gone fails.
        next = unsafe { GetWindow(child, GW_HWNDNEXT) };
    }
    found
}

/// `view`'s host window, a direct child of its window.
pub fn host(view: &WebView) -> windows::core::Result<HWND> {
    let controller = view.controller();
    let mut host = HWND::default();
    // SAFETY: the controller is alive (held by `view`), this is the UI thread
    // that owns it, and the out parameter is a local.
    unsafe { controller.ParentWindow(&mut host) }?;
    Ok(host)
}

/// Whether `hwnd` is `host` or a window inside it.
pub fn within(host: HWND, hwnd: HWND) -> bool {
    // SAFETY: takes two handles by value and only reads the window tree.
    hwnd == host || unsafe { IsChild(host, hwnd) }.as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_read_by_point_and_written_as_png() {
        // Two pixels side by side, as BGRA: red, then blue.
        let shot = Shot { width: 2, height: 1, bgra: vec![0, 0, 255, 0, 255, 0, 0, 0] };
        assert_eq!(shot.at(0, 0), Some((255, 0, 0)));
        assert_eq!(shot.at(1, 0), Some((0, 0, 255)));
        assert_eq!((shot.at(2, 0), shot.at(0, 1), shot.at(-1, 0)), (None, None, None));
        let png = shot.png();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n") && png.ends_with(b"IEND\xae\x42\x60\x82"));
        let at = png.windows(4).position(|w| w == b"IDAT").expect("an IDAT chunk");
        let len = u32::from_be_bytes(png[at - 4..at].try_into().expect("four bytes")) as usize;
        let rows = miniz_oxide::inflate::decompress_to_vec_zlib(&png[at + 4..at + 4 + len]).expect("zlib data");
        assert_eq!(rows, [0, 255, 0, 0, 0, 0, 255]);
    }
}
