//! Native Windows export dialog. All COM interfaces live on the save worker's STA.
use super::ExportError;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{ffi::OsString, num::NonZeroIsize, os::windows::ffi::OsStringExt, path::PathBuf};
use windows::{
    core::{w, HRESULT},
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED,
        },
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE,
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            },
            Shell::{
                Common::COMDLG_FILTERSPEC, FileSaveDialog, IFileSaveDialog, FOS_FORCEFILESYSTEM,
                FOS_NOCHANGEDIR, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, SIGDN_FILESYSPATH,
            },
        },
    },
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetLastActivePopup, GetWindowThreadProcessId, PostMessageW, GA_ROOTOWNER, WM_CLOSE,
};

pub(super) fn owner(window: &(impl HasWindowHandle + ?Sized)) -> Option<NonZeroIsize> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd),
        _ => None,
    }
}

// Run on the UI thread. Close only our owned popup, including an overwrite prompt.
// GetLastActivePopup can also return the owner before the modal dialog is visible.
pub(super) fn dismiss(window: &(impl HasWindowHandle + ?Sized)) {
    let Some(owner) = owner(window) else { return };
    let hwnd = owner.get() as *mut _;
    unsafe {
        let popup = GetLastActivePopup(hwnd);
        let mut pid = 0;
        if popup != hwnd
            && !popup.is_null()
            && GetAncestor(popup, GA_ROOTOWNER) == hwnd
            && GetWindowThreadProcessId(popup, &mut pid) != 0
            && pid == std::process::id()
        {
            PostMessageW(popup, WM_CLOSE, 0, 0);
        }
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

type SetDpi = unsafe extern "system" fn(DPI_AWARENESS_CONTEXT) -> DPI_AWARENESS_CONTEXT;

struct ThreadDpi {
    set: SetDpi,
    previous: DPI_AWARENESS_CONTEXT,
}

impl ThreadDpi {
    fn enter() -> Result<Option<Self>, ExportError> {
        // Early Windows 10 builds inherit the GUI's process DPI policy. Resolve
        // the thread override at runtime so those systems can still start.
        unsafe {
            let user32 = GetModuleHandleW(w!("user32.dll").as_ptr());
            let Some(proc) =
                GetProcAddress(user32, c"SetThreadDpiAwarenessContext".as_ptr().cast())
            else {
                return Ok(None);
            };
            let set: SetDpi = std::mem::transmute(proc);
            let mut previous = set(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            if previous.0.is_null() {
                // Windows 10 1607 supports thread DPI overrides but predates PMv2.
                previous = set(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE);
            }
            if previous.0.is_null() {
                return Err(ExportError::Windows("DPI", HRESULT::from_thread().0));
            }
            Ok(Some(Self { set, previous }))
        }
    }
}

impl Drop for ThreadDpi {
    fn drop(&mut self) {
        unsafe {
            (self.set)(self.previous);
        }
    }
}

fn stage(name: &'static str) -> impl FnOnce(windows::core::Error) -> ExportError {
    move |error| ExportError::Windows(name, error.code().0)
}

fn configure(english: bool, history: bool) -> windows::core::Result<IFileSaveDialog> {
    let title = match (english, history) {
        (true, true) => w!("Export event history"),
        (false, true) => w!("导出日志"),
        (true, false) => w!("Export settings"),
        (false, false) => w!("导出设置"),
    };
    let name = if history {
        w!("bitnet-events.json")
    } else {
        w!("bitnet-settings.json")
    };
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(
            dialog.GetOptions()?
                | FOS_FORCEFILESYSTEM
                | FOS_PATHMUSTEXIST
                | FOS_NOCHANGEDIR
                | FOS_OVERWRITEPROMPT,
        )?;
        dialog.SetTitle(title)?;
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: w!("JSON (*.json)"),
            pszSpec: w!("*.json"),
        }])?;
        dialog.SetDefaultExtension(w!("json"))?;
        dialog.SetFileName(name)?;
        Ok(dialog)
    }
}

pub(super) fn choose(
    owner: NonZeroIsize,
    english: bool,
    history: bool,
) -> Result<Option<PathBuf>, ExportError> {
    let hwnd = HWND(owner.get() as *mut _);
    let mut pid = 0;
    unsafe {
        if GetWindowThreadProcessId(hwnd.0, &mut pid) == 0 || pid != std::process::id() {
            return Err(ExportError::Dialog);
        }
        let _dpi = ThreadDpi::enter()?;

        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(stage("COM"))?;
        let _apartment = Apartment;
        let dialog = configure(english, history).map_err(stage("FileSaveDialog"))?;
        match dialog.Show(Some(hwnd)) {
            Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => {
                return Ok(None)
            }
            other => other.map_err(stage("Show"))?,
        }
        let item = dialog.GetResult().map_err(stage("GetResult"))?;
        let path = item
            .GetDisplayName(SIGDN_FILESYSPATH)
            .map_err(stage("GetDisplayName"))?;
        if path.is_null() {
            return Err(ExportError::Dialog);
        }
        let value = OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.0.cast()));
        Ok(Some(PathBuf::from(value)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_dialog_keeps_json_names_and_overwrite_checks() {
        // Exercise Shell configuration on an STA without displaying a dialog.
        std::thread::spawn(|| unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            let _apartment = Apartment;
            for (history, filename) in [
                (false, "bitnet-settings.json"),
                (true, "bitnet-events.json"),
            ] {
                let dialog = configure(!history, history).unwrap();
                let flags = dialog.GetOptions().unwrap();
                let required =
                    FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR | FOS_OVERWRITEPROMPT;
                assert_eq!(flags & required, required);
                let path = dialog.GetFileName().unwrap();
                let value = OsString::from_wide(path.as_wide());
                CoTaskMemFree(Some(path.0.cast()));
                assert_eq!(value, filename);
            }
        })
        .join()
        .unwrap();
    }
}
