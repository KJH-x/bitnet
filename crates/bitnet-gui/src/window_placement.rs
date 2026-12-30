//! Restore a Win32 window using native coordinates for mixed-DPI monitors.
use std::{mem::size_of, ptr};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONULL,
        MONITOR_DEFAULTTOPRIMARY,
    },
    UI::WindowsAndMessaging::{
        FlashWindowEx, GetClientRect, GetForegroundWindow, GetWindowRect, IsIconic,
        IsWindowVisible, IsZoomed, SetForegroundWindow, SetWindowPos, ShowWindow, FLASHWINFO,
        FLASHW_TRAY, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_RESTORE, SW_SHOW,
    },
};

/// Read all bounds in one owner-thread callback. Match iced's outer
/// position and inner size in logical pixels. Never save minimized bounds.
pub(crate) fn capture(
    window: &(impl HasWindowHandle + ?Sized),
    compact: bool,
) -> Option<crate::gui_preferences::Geometry> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    let RawWindowHandle::Win32(handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    let hwnd = handle.hwnd.get() as windows_sys::Win32::Foundation::HWND;
    let mut outer = RECT::default();
    let mut inner = RECT::default();
    // SAFETY: iced lends this HWND for the duration of window::run on
    // its owning thread. All pointers are to local initialized rectangles.
    unsafe {
        if IsIconic(hwnd) != 0
            || GetWindowRect(hwnd, &mut outer) == 0
            || GetClientRect(hwnd, &mut inner) == 0
            || inner.right <= 0
            || inner.bottom <= 0
        {
            return None;
        }
        // Older Windows 10 builds lack this export. Skip a geometry sample
        // when the monitor DPI is unknown instead of storing physical pixels.
        let user32 = GetModuleHandleW(windows::core::w!("user32.dll").as_ptr());
        let proc = GetProcAddress(user32, c"GetDpiForWindow".as_ptr().cast())?;
        let get_dpi: unsafe extern "system" fn(windows_sys::Win32::Foundation::HWND) -> u32 =
            std::mem::transmute(proc);
        let dpi = get_dpi(hwnd);
        if dpi == 0 {
            return None;
        }
        let scale = dpi as f32 / 96.;
        Some(crate::gui_preferences::Geometry::new(
            Some(iced::Point::new(
                outer.left as f32 / scale,
                outer.top as f32 / scale,
            )),
            iced::Size::new(inner.right as f32 / scale, inner.bottom as f32 / scale),
            IsZoomed(hwnd) != 0,
            compact,
        ))
    }
}

pub(crate) fn restore(window: &(impl HasWindowHandle + ?Sized)) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let hwnd = handle.hwnd.get() as windows_sys::Win32::Foundation::HWND;

    // This runs on the owning window thread via iced::window::run.
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        } else if IsWindowVisible(hwnd) == 0 {
            ShowWindow(hwnd, SW_SHOW);
        }
        let mut bounds = RECT::default();
        if GetWindowRect(hwnd, &mut bounds) != 0
            && MonitorFromRect(&bounds, MONITOR_DEFAULTTONULL).is_null()
        {
            let monitor = MonitorFromRect(&bounds, MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..MONITORINFO::default()
            };
            if !monitor.is_null() && GetMonitorInfoW(monitor, &mut info) != 0 {
                SetWindowPos(
                    hwnd,
                    ptr::null_mut(),
                    info.rcWork.left + 40,
                    info.rcWork.top + 40,
                    0,
                    0,
                    SWP_NOZORDER | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
        if GetForegroundWindow() != hwnd && SetForegroundWindow(hwnd) == 0 {
            FlashWindowEx(&FLASHWINFO {
                cbSize: size_of::<FLASHWINFO>() as u32,
                hwnd,
                dwFlags: FLASHW_TRAY,
                uCount: 2,
                dwTimeout: 0,
            });
        }
    }
}

/// Move and resize together so the central card stays at the same physical pixel.
pub(crate) fn anchored(
    window: &(impl HasWindowHandle + ?Sized),
    dir: f32,
    scale: f32,
    size: iced::Size,
) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let hwnd = handle.hwnd.get() as windows_sys::Win32::Foundation::HWND;
    let mut bounds = RECT::default();
    let dx = ((276. * scale).round() - (6. * scale).round()) as i32 * dir as i32;
    unsafe {
        if GetWindowRect(hwnd, &mut bounds) != 0 {
            SetWindowPos(
                hwnd,
                ptr::null_mut(),
                bounds.left - dx,
                bounds.top,
                (size.width * scale).round() as i32,
                (size.height * scale).round() as i32,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
    }
}
