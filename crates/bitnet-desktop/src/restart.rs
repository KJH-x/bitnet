use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::Recovery::{
        RegisterApplicationRestart, RESTART_NO_CRASH, RESTART_NO_HANG, RESTART_NO_REBOOT,
    },
    UI::{
        Shell::{DefSubclassProc, SetWindowSubclass},
        WindowsAndMessaging::{WM_CLOSE, WM_ENDSESSION, WM_QUERYENDSESSION},
    },
};

static TRAY_STOPPING: AtomicBool = AtomicBool::new(false);
static SESSION_ENDING: AtomicBool = AtomicBool::new(false);

pub fn register(arguments: &str) {
    if !crate::preview_only() {
        let arguments: Vec<u16> = arguments.encode_utf16().chain([0]).collect();
        unsafe {
            RegisterApplicationRestart(
                arguments.as_ptr(),
                RESTART_NO_CRASH | RESTART_NO_HANG | RESTART_NO_REBOOT,
            )
        };
    }
}

pub(crate) fn observe_tray(window: HWND) {
    unsafe { SetWindowSubclass(window, Some(tray_window_message), 1, 0) };
}

pub(crate) fn tray_stopping() -> bool {
    TRAY_STOPPING.load(Ordering::Acquire)
}

pub(crate) fn tray_suspending() -> bool {
    tray_stopping() || SESSION_ENDING.load(Ordering::Acquire)
}

unsafe extern "system" fn tray_window_message(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    match message {
        WM_QUERYENDSESSION => {
            SESSION_ENDING.store(true, Ordering::Release);
            1
        }
        WM_ENDSESSION if wparam == 0 => {
            SESSION_ENDING.store(false, Ordering::Release);
            0
        }
        WM_CLOSE => {
            TRAY_STOPPING.store(true, Ordering::Release);
            0
        }
        WM_ENDSESSION if wparam != 0 => {
            TRAY_STOPPING.store(true, Ordering::Release);
            0
        }
        _ => unsafe { DefSubclassProc(window, message, wparam, lparam) },
    }
}
