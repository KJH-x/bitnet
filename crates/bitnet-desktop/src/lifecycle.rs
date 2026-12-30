//! Bounded, best-effort lifecycle diagnostics. Never wait for disk on an
//! activation or event thread. Only pass state labels, ids and counters.
use std::{
    fmt,
    sync::{mpsc, OnceLock},
    thread,
    time::Instant,
};

pub fn lifecycle(event: &'static str, details: impl fmt::Display) {
    static START: OnceLock<Instant> = OnceLock::new();
    static SENDER: OnceLock<mpsc::SyncSender<String>> = OnceLock::new();
    let elapsed = START.get_or_init(Instant::now).elapsed().as_millis();
    let log = SENDER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel(128);
        let _ = thread::Builder::new()
            .name("bitnet-desktop-log".into())
            .spawn(move || {
                let _ = write_log(rx);
            });
        tx
    });
    let _ = log.try_send(format!(
        "{} pid={} ms={elapsed} {event} {details}\n",
        bitnet_core::now_secs(),
        std::process::id()
    ));
}

fn write_log(rx: mpsc::Receiver<String>) -> Result<(), bitnet_core::AppError> {
    use bitnet_platform::{
        paths, prepare_private_directory, read_private_file, write_private_file,
    };
    let folder = paths(bitnet_core::Scope::User)?.log_dir;
    prepare_private_directory(&folder)?;
    let tray = std::env::current_exe()
        .is_ok_and(|p| p.file_stem().is_some_and(|name| name == "bitnet-tray"));
    let file = folder.join(if tray {
        "tray-lifecycle.log"
    } else {
        "gui-lifecycle.log"
    });
    let mut data = read_private_file(&file)?.unwrap_or_default();
    while let Ok(first) = rx.recv() {
        data.extend(first.as_bytes());
        for line in rx.try_iter().take(127) {
            data.extend(line.as_bytes());
        }
        if data.len() > 64 * 1024 {
            let excess = data.len() - 48 * 1024;
            let trim = data[excess..]
                .iter()
                .position(|b| *b == b'\n')
                .map_or(excess, |n| excess + n + 1);
            data.drain(..trim);
        }
        write_private_file(&file, &data)?;
    }
    Ok(())
}

/// Publish whether an unresponsive GUI can be recovered without losing edits.
/// On other platforms the coordinator never kills a previously ready window.
pub fn allow_recovery(allowed: bool) {
    #[cfg(windows)]
    recovery::set(allowed);
    #[cfg(not(windows))]
    let _ = allowed;
}

#[cfg(windows)]
pub(crate) mod recovery {
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        ptr,
        sync::OnceLock,
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, FILETIME, HANDLE, WAIT_OBJECT_0},
        System::Threading::{
            CreateEventW, GetCurrentProcess, GetProcessTimes, OpenEventW, ResetEvent, SetEvent,
            WaitForSingleObject, SYNCHRONIZATION_SYNCHRONIZE,
        },
    };

    pub(crate) fn birth(handle: HANDLE) -> Option<u64> {
        let mut created = FILETIME::default();
        let mut exited = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        (unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) } != 0)
            .then_some((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
    }

    fn name(pid: u32, created: u64) -> Vec<u16> {
        format!("Local\\BitNetGuiRecovery-{pid}-{created}\0")
            .encode_utf16()
            .collect()
    }

    pub(super) fn set(allowed: bool) {
        static EVENT: OnceLock<Option<OwnedHandle>> = OnceLock::new();
        let event = EVENT.get_or_init(|| {
            let created = birth(unsafe { GetCurrentProcess() })?;
            let raw = unsafe {
                CreateEventW(
                    ptr::null(),
                    1,
                    0,
                    name(std::process::id(), created).as_ptr(),
                )
            };
            (!raw.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(raw) })
        });
        if let Some(handle) = event {
            unsafe {
                if allowed {
                    SetEvent(handle.as_raw_handle());
                } else {
                    ResetEvent(handle.as_raw_handle());
                }
            }
        }
    }

    /// No event exists until the first window is ready. Fail closed on access
    /// errors. This signal can only veto recovery of a process we already own.
    pub(crate) fn allowed(pid: u32, created: u64) -> Option<bool> {
        let raw =
            unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, name(pid, created).as_ptr()) };
        if raw.is_null() {
            return (std::io::Error::last_os_error().raw_os_error()
                != Some(ERROR_FILE_NOT_FOUND as i32))
            .then_some(false);
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        Some(unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) } == WAIT_OBJECT_0)
    }

    #[test]
    fn only_the_current_process_generation_can_publish_recovery_readiness() {
        let current = unsafe { GetCurrentProcess() };
        let created = birth(current).expect("test process creation time");
        let pid = std::process::id();
        set(false);
        assert_eq!(allowed(pid, created), Some(false));
        set(true);
        assert_eq!(allowed(pid, created), Some(true));
        assert_eq!(allowed(pid, created.wrapping_add(1)), None);
        set(false);
        assert_eq!(allowed(pid, created), Some(false));
    }
}
