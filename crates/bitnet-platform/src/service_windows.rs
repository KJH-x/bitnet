use super::*;
use crate::{error, windows::wide, WINDOWS_SERVICE_NAME};
use bitnet_core::ErrorCode;
use std::{
    ptr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex, OnceLock,
    },
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::*,
    Security::*,
    System::{Services::*, Threading::*},
};
type Callback = Box<dyn FnOnce() -> Result<(), AppError> + Send>;
static CALLBACK: OnceLock<Mutex<Option<Callback>>> = OnceLock::new();
static RESULT: Mutex<Option<Result<(), AppError>>> = Mutex::new(None);
static STATUS_HANDLE: AtomicUsize = AtomicUsize::new(0);

// One SCM dispatch per process. The handler records only a timestamp and
// thread counters. File I/O belongs to the engine, outside the handler.
static DISPATCHER_TID: OnceLock<u32> = OnceLock::new();
static SERVICE_MAIN_TID: OnceLock<u32> = OnceLock::new();
static RUNTIME_TID: OnceLock<u32> = OnceLock::new();
static STOP_RECEIVED: OnceLock<Sample> = OnceLock::new();
static STOP_REPORT: OnceLock<Instant> = OnceLock::new();

struct Sample {
    at: Instant,
    tid: u32,
    cpu_us: Option<u64>,
}

impl Sample {
    fn now() -> Self {
        let at = Instant::now();
        let tid = unsafe { GetCurrentThreadId() };
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        let ok = unsafe { GetThreadTimes(GetCurrentThread(), created, exited, kernel, user) };
        let ticks = |t: &FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        let cpu_us = (ok != 0).then(|| (ticks(kernel) + ticks(user)) / 10);
        Self { at, tid, cpu_us }
    }
}

/// Timing for the active Windows service only. CPU counters are cumulative
/// per thread and must be compared within the same PID and TID.
pub fn service_timing(stage: &'static str) -> Option<serde_json::Value> {
    let main_tid = SERVICE_MAIN_TID.get()?;
    let stop = STOP_RECEIVED.get();
    let now = Sample::now();
    if stage == "runtime_enter" {
        let _ = RUNTIME_TID.set(now.tid);
    }
    Some(serde_json::json!({
        "stage": stage,
        "pid": std::process::id(),
        "dispatcher_tid": DISPATCHER_TID.get(),
        "service_main_tid": main_tid,
        "runtime_tid": RUNTIME_TID.get(),
        "tid": now.tid,
        "thread_cpu_us": now.cpu_us,
        "control_tid": stop.map(|s| s.tid),
        "control_cpu_us": stop.and_then(|s| s.cpu_us),
        "since_stop_ms": stop.map(|s| now.at.saturating_duration_since(s.at).as_millis()),
        "stop_report_ms": stop.zip(STOP_REPORT.get()).map(|(s, report)| report.saturating_duration_since(s.at).as_millis()),
    }))
}

pub(super) fn status() -> ServiceStatus {
    unsafe {
        let manager = OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT);
        if manager.is_null() {
            return ServiceStatus {
                installed: true,
                detail: Some(
                    "Service manager could not be queried; automatic fallback is disabled".into(),
                ),
                ..Default::default()
            };
        }
        let name = wide(WINDOWS_SERVICE_NAME);
        let service = OpenServiceW(
            manager,
            name.as_ptr(),
            SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG,
        );
        if service.is_null() {
            let missing = GetLastError() == ERROR_SERVICE_DOES_NOT_EXIST;
            CloseServiceHandle(manager);
            return ServiceStatus {
                installed: !missing,
                detail: if missing {
                    None
                } else {
                    Some("Cannot query the installed service".into())
                },
                ..Default::default()
            };
        }
        let mut state: SERVICE_STATUS_PROCESS = std::mem::zeroed();
        let mut needed = 0;
        let ok = QueryServiceStatusEx(
            service,
            SC_STATUS_PROCESS_INFO,
            (&mut state as *mut SERVICE_STATUS_PROCESS).cast(),
            std::mem::size_of_val(&state) as u32,
            &mut needed,
        );
        let mut length = 0;
        QueryServiceConfigW(service, ptr::null_mut(), 0, &mut length);
        let mut storage = vec![0u64; (length as usize).div_ceil(8)];
        let mut start_type = None;
        if length > 0
            && QueryServiceConfigW(service, storage.as_mut_ptr().cast(), length, &mut length) != 0
        {
            start_type = Some((*storage.as_ptr().cast::<QUERY_SERVICE_CONFIGW>()).dwStartType);
        }
        CloseServiceHandle(service);
        CloseServiceHandle(manager);
        ServiceStatus {
            installed: true,
            running: ok != 0 && state.dwCurrentState == SERVICE_RUNNING,
            enabled: start_type == Some(SERVICE_AUTO_START),
            detail: if ok == 0 {
                Some("Cannot query service runtime status".into())
            } else if !matches!(state.dwCurrentState, SERVICE_RUNNING | SERVICE_STOPPED) {
                Some("The system service is changing state".into())
            } else if start_type.is_none() {
                Some("Cannot query service startup configuration".into())
            } else {
                None
            },
        }
    }
}
pub(super) fn is_admin() -> bool {
    unsafe {
        let mut token = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut value: TOKEN_ELEVATION = std::mem::zeroed();
        let mut n = 0;
        let result = GetTokenInformation(
            token,
            TokenElevation,
            (&mut value as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of_val(&value) as u32,
            &mut n,
        ) != 0
            && value.TokenIsElevated != 0;
        CloseHandle(token);
        result
    }
}
fn report(state: u32, exit: u32) {
    unsafe {
        let handle = if state == SERVICE_STOPPED {
            STATUS_HANDLE.swap(0, Ordering::AcqRel)
        } else {
            STATUS_HANDLE.load(Ordering::Acquire)
        } as SERVICE_STATUS_HANDLE;
        if !handle.is_null() {
            let status = SERVICE_STATUS {
                dwServiceType: SERVICE_WIN32_OWN_PROCESS,
                dwCurrentState: state,
                dwControlsAccepted: if state == SERVICE_RUNNING {
                    SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
                } else {
                    0
                },
                dwWin32ExitCode: exit,
                dwServiceSpecificExitCode: 0,
                dwCheckPoint: 0,
                dwWaitHint: if state == SERVICE_STOP_PENDING {
                    15000
                } else {
                    0
                },
            };
            SetServiceStatus(handle, &status);
        }
    }
}
unsafe extern "system" fn handler(
    control: u32,
    _: u32,
    _: *mut std::ffi::c_void,
    _: *mut std::ffi::c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            STOP_RECEIVED.get_or_init(Sample::now);
            report(SERVICE_STOP_PENDING, 0);
            STOPPING.send_replace(true);
            0
        }
        SERVICE_CONTROL_INTERROGATE => 0,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}
unsafe extern "system" fn main(_: u32, _: *mut *mut u16) {
    let _ = SERVICE_MAIN_TID.set(GetCurrentThreadId());
    let name = wide(WINDOWS_SERVICE_NAME);
    let handle = RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(handler), ptr::null());
    if handle.is_null() {
        *RESULT.lock().unwrap() = Some(Err(error(
            ErrorCode::Unavailable,
            "Cannot register service control handler",
        )));
        return;
    }
    STATUS_HANDLE.store(handle as usize, Ordering::Release);
    report(SERVICE_START_PENDING, 0);
    let callback = CALLBACK.get().and_then(|c| c.lock().ok()?.take());
    report(SERVICE_RUNNING, 0);
    let result = match callback {
        Some(c) => std::panic::catch_unwind(std::panic::AssertUnwindSafe(c)).unwrap_or_else(|_| {
            Err(error(
                ErrorCode::Internal,
                "Service engine terminated unexpectedly",
            ))
        }),
        None => Err(error(
            ErrorCode::Internal,
            "Service engine was not configured",
        )),
    };
    let exit = if result.is_ok() {
        0
    } else {
        ERROR_PROCESS_ABORTED
    };
    // The dispatcher can return immediately after SERVICE_STOPPED.
    *RESULT.lock().unwrap() = Some(result);
    let _ = STOP_REPORT.set(Instant::now());
    report(SERVICE_STOPPED, exit);
}
pub(super) fn run(
    callback: impl FnOnce() -> Result<(), AppError> + Send + 'static,
) -> Result<(), AppError> {
    CALLBACK
        .set(Mutex::new(Some(Box::new(callback))))
        .map_err(|_| {
            error(
                ErrorCode::Busy,
                "Service host can only run once per process",
            )
        })?;
    let mut name = wide(WINDOWS_SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: ptr::null_mut(),
            lpServiceProc: None,
        },
    ];
    let _ = DISPATCHER_TID.set(unsafe { GetCurrentThreadId() });
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        return Err(error(
            ErrorCode::Unavailable,
            "The service host must be launched by Windows Service Control Manager",
        ));
    }
    RESULT
        .lock()
        .unwrap()
        .take()
        .unwrap_or_else(|| Err(error(ErrorCode::Unavailable, "Service host did not run")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_sample_identifies_calling_thread_and_separate_cpu_clock() {
        let first = Sample::now();
        let next = Sample::now();
        assert_eq!(first.tid, unsafe { GetCurrentThreadId() });
        assert_eq!(first.tid, next.tid);
        assert!(next.cpu_us.unwrap() >= first.cpu_us.unwrap());
        assert!(next.at >= first.at);
        assert!(service_timing("runtime_enter").is_none());
    }
}
