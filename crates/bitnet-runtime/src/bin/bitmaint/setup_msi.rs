//! Check the execute sequence, not the presence of a service process.
//! This is an instantaneous observation. Never hold the mutex across MSI calls.
use bitnet_core::{AppError, ErrorCode};
use bitnet_runtime::maintenance::windows_setup;
use std::io;
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_INSTALL_ALREADY_RUNNING, WAIT_ABANDONED,
        WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    System::Threading::{
        OpenMutexW, ReleaseMutex, WaitForSingleObject, SYNCHRONIZATION_SYNCHRONIZE,
    },
};

const EXECUTE: &str = r"Global\_MSIExecute";
const OCCUPIED: &str =
    "Windows Installer is busy (1618). Wait for the other installation to finish and retry.";
const UNREADABLE: &str = "Could not check Windows Installer availability.";

// Distinguish an early refusal from a 1618 during the transaction, including
// across UAC. Only trust the worker's process exit code for this decision.
const WORKER_BUSY: u32 = 0x4255_0001;
const WORKER_UNKNOWN: u32 = 0x4255_0002;

fn occupied(name: &str) -> io::Result<bool> {
    let name = name.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    // SAFETY: the string is terminated and lives through the call. The handle
    // is closed on every path; a successful wait transfers ownership to us.
    unsafe {
        let mutex = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr());
        if mutex.is_null() {
            let err = io::Error::last_os_error();
            return if err.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) {
                Ok(false)
            } else {
                Err(err)
            };
        }
        let result = match WaitForSingleObject(mutex, 0) {
            WAIT_TIMEOUT => Ok(true),
            WAIT_OBJECT_0 | WAIT_ABANDONED => {
                if ReleaseMutex(mutex) == 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(false)
                }
            }
            _ => Err(io::Error::last_os_error()),
        };
        CloseHandle(mutex);
        result
    }
}

pub(super) fn check() -> Result<(), AppError> {
    match occupied(EXECUTE) {
        Ok(false) => Ok(()),
        Ok(true) => Err(AppError::new(ErrorCode::Busy, OCCUPIED)),
        Err(_) => Err(AppError::new(ErrorCode::Unavailable, UNREADABLE)),
    }
}

pub(super) fn refused(error: &AppError) -> bool {
    matches!(error.message.as_str(), OCCUPIED | UNREADABLE)
}

pub(super) fn exit_code(error: &AppError, worker: bool) -> i32 {
    if worker && refused(error) {
        if error.message == OCCUPIED {
            WORKER_BUSY as i32
        } else {
            WORKER_UNKNOWN as i32
        }
    } else if error.message == OCCUPIED || windows_setup::is_msi_busy(error) {
        ERROR_INSTALL_ALREADY_RUNNING as i32
    } else {
        error.code.exit_code()
    }
}

pub(super) fn worker_refusal(code: u32) -> Option<AppError> {
    match code {
        WORKER_BUSY => Some(AppError::new(ErrorCode::Busy, OCCUPIED)),
        WORKER_UNKNOWN => Some(AppError::new(ErrorCode::Unavailable, UNREADABLE)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Threading::CreateMutexW;

    #[test]
    fn detects_a_held_mutex_and_leaves_idle_mutex_available() {
        let name = format!(r"Local\BitNet-setup-test-{}", std::process::id());
        assert!(!occupied(&name).unwrap());
        let wide = name.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
        let handle = unsafe { CreateMutexW(std::ptr::null(), 1, wide.as_ptr()) };
        assert!(!handle.is_null());
        let probe = || std::thread::scope(|s| s.spawn(|| occupied(&name)).join().unwrap().unwrap());
        let busy = probe();
        assert_ne!(unsafe { ReleaseMutex(handle) }, 0);
        let idle = probe();
        let again = probe();
        unsafe { CloseHandle(handle) };
        assert!(busy);
        assert!(!idle && !again);
    }

    #[test]
    fn preflight_refusals_survive_uac_without_masking_other_busy_errors() {
        for (status, exit) in [
            (WORKER_BUSY, 1618),
            (WORKER_UNKNOWN, ErrorCode::Unavailable.exit_code()),
        ] {
            let e = worker_refusal(status).unwrap();
            assert!(refused(&e));
            assert_eq!(exit_code(&e, true) as u32, status);
            assert_eq!(exit_code(&e, false), exit);
        }
        let e = AppError::new(ErrorCode::Busy, "BitNet processes changed");
        assert_eq!(exit_code(&e, false), 4);
        assert!(!refused(&e));
        assert!(worker_refusal(1618).is_none());
    }
}
