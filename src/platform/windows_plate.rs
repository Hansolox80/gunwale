//! What goes with the pointer that holds a tab outside of its window: a small window with the name of the
//! tab. It is drawn once, and the system moves the picture. It never gets the pointer or the keyboard.

use tao::dpi::PhysicalPosition;
use tao::event_loop::EventLoopWindowTarget;
use tao::window::Window;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CLEARTYPE_QUALITY, CreateCompatibleDC, CreateDIBSection,
    CreateFontIndirectW, CreateSolidBrush, DIB_RGB_COLORS, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    DeleteDC, DeleteObject, DrawTextW, FillRect, GdiFlush, LOGFONTW, SelectObject, SetBkMode, SetTextColor,
    TRANSPARENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos, ULW_ALPHA,
    UpdateLayeredWindow, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use super::{PLATE, WindowThemeColors};

pub struct Plate(HWND);

fn color((r, g, b): (u8, u8, u8)) -> COLORREF {
    COLORREF(u32::from_le_bytes([r, g, b, 0]))
}

impl Plate {
    pub fn new<T>(_: &EventLoopWindowTarget<T>, over: &Window, title: &str, colors: WindowThemeColors) -> Option<Self> {
        let scale = crate::platform::scale_of(over);
        let size = |points: f64| (points * scale).round() as i32;
        let (width, height) = (size(PLATE.0), size(PLATE.1));
        // SAFETY: plain calls with handles that live until they are given back below. The picture has
        // exactly `width * height` pixels of 4 bytes.
        unsafe {
            let window = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                w!("STATIC"),
                None,
                WS_POPUP,
                0,
                0,
                width,
                height,
                None,
                None,
                None,
                None,
            )
            .inspect_err(|e| tracing::warn!("no plate for a dragged tab: {e}"))
            .ok()?;
            let plate = Self(window);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let picture = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let dc = CreateCompatibleDC(None);
            let first = SelectObject(dc, picture.into());

            let whole = RECT { left: 0, top: 0, right: width, bottom: height };
            let ground = CreateSolidBrush(color(colors.raised()));
            FillRect(dc, &whole, ground);
            let _ = DeleteObject(ground.into());
            let mut look = LOGFONTW { lfHeight: -size(12.0), lfQuality: CLEARTYPE_QUALITY, ..Default::default() };
            for (to, from) in look.lfFaceName.iter_mut().zip("Segoe UI".encode_utf16()) {
                *to = from;
            }
            let font = CreateFontIndirectW(&look);
            let first_font = SelectObject(dc, font.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, color(colors.text));
            // No more than what can show: the end gets dots.
            let mut text: Vec<u16> = title.chars().take(200).collect::<String>().encode_utf16().collect();
            let mut inside = RECT { left: size(10.0), right: width - size(10.0), ..whole };
            DrawTextW(dc, &mut text, &mut inside, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);
            let _ = GdiFlush();
            // What GDI draws has no opacity of its own.
            for pixel in std::slice::from_raw_parts_mut(bits.cast::<u32>(), (width * height) as usize) {
                *pixel |= 0xff00_0000;
            }
            let blend = BLENDFUNCTION { SourceConstantAlpha: 240, ..Default::default() };
            let (from, size) = (POINT::default(), SIZE { cx: width, cy: height });
            let drawn = UpdateLayeredWindow(
                window,
                None,
                None,
                Some(&size),
                Some(dc),
                Some(&from),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            SelectObject(dc, first_font);
            SelectObject(dc, first);
            let _ = DeleteObject(font.into());
            let _ = DeleteObject(picture.into());
            let _ = DeleteDC(dc);
            drawn.inspect_err(|e| tracing::warn!("a dragged tab has no picture: {e}")).ok()?;
            Some(plate)
        }
    }

    pub fn show_at(&self, at: PhysicalPosition<f64>) {
        let flags = SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
        // SAFETY: a window of ours that lives as long as this.
        let _ = unsafe { SetWindowPos(self.0, Some(HWND_TOPMOST), at.x as i32, at.y as i32, 0, 0, flags) };
    }
}

impl Drop for Plate {
    fn drop(&mut self) {
        // SAFETY: as above, on the thread that made it.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}
