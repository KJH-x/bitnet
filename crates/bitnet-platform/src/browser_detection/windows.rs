use super::*;
use crate::windows::{current_sid, process_sid, wide, wide_string};
use serde_json::{Map, Value};
use std::{
    ffi::{c_void, OsString},
    os::windows::ffi::OsStringExt,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, GetLastError, GlobalFree, LocalFree, ERROR_ACCESS_DENIED,
        ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, ERROR_PATH_NOT_FOUND, HANDLE,
        INVALID_HANDLE_VALUE, UNICODE_STRING,
    },
    Networking::WinHttp::{
        WinHttpGetIEProxyConfigForCurrentUser, WINHTTP_CURRENT_USER_IE_PROXY_CONFIG,
    },
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
        LibraryLoader::{GetModuleHandleW, GetProcAddress},
        Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
            HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, REG_DWORD, REG_EXPAND_SZ, REG_SZ,
        },
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{
            GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
    UI::Shell::CommandLineToArgvW,
};

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

fn status(code: u32) -> ProbeStatus {
    match code {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => ProbeStatus::Absent,
        ERROR_ACCESS_DENIED => ProbeStatus::PermissionDenied,
        _ => ProbeStatus::Unknown,
    }
}

pub(super) fn read_registry(
    path: &str,
    names: &[&str],
    machine: bool,
) -> Result<Value, ProbeStatus> {
    read_registry_view(path, names, machine, 0)
}

pub(super) fn read_registry_view(
    path: &str,
    names: &[&str],
    machine: bool,
    wow: u32,
) -> Result<Value, ProbeStatus> {
    let root = if machine {
        HKEY_LOCAL_MACHINE
    } else {
        HKEY_CURRENT_USER
    };
    let mut key = null_mut();
    let code = unsafe {
        RegOpenKeyExW(
            root,
            wide(path).as_ptr(),
            0,
            KEY_QUERY_VALUE | wow,
            &mut key,
        )
    };
    if code != 0 {
        return Err(status(code));
    }
    let key = Key(key);
    let mut values = Map::new();
    for &name in names {
        if let Some(value) = registry_value(&key, name)? {
            values.insert(name.to_owned(), value);
        }
    }
    Ok(Value::Object(values))
}

fn registry_value(key: &Key, name: &str) -> Result<Option<Value>, ProbeStatus> {
    let name = wide(name);
    let mut size = 0;
    let mut kind = 0;
    let read = |kind: &mut u32, bytes: *mut u8, size: &mut u32| unsafe {
        RegQueryValueExW(key.0, name.as_ptr(), null(), kind, bytes, size)
    };
    let code = read(&mut kind, null_mut(), &mut size);
    if code == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if code != 0 || size > 64 * 1024 {
        return Err(status(code));
    }
    let mut bytes = vec![0; size as usize];
    let code = read(&mut kind, bytes.as_mut_ptr(), &mut size);
    if code != 0 {
        return Err(status(code));
    }
    bytes.truncate(size as usize);
    Ok(match kind {
        REG_DWORD => <[u8; 4]>::try_from(bytes)
            .ok()
            .map(u32::from_le_bytes)
            .map(Value::from),
        REG_SZ | REG_EXPAND_SZ if bytes.len().is_multiple_of(2) => {
            let units: Vec<_> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .take_while(|unit| *unit != 0)
                .collect();
            String::from_utf16(&units).ok().map(Value::String)
        }
        _ => None,
    })
}

type QueryProcess = unsafe extern "system" fn(HANDLE, i32, *mut c_void, u32, *mut u32) -> i32;

pub(super) fn processes() -> ProcessInventory {
    let mut session = 0;
    let Ok(sid) = current_sid() else {
        return ProcessInventory {
            incomplete: true,
            ..ProcessInventory::default()
        };
    };
    if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) } == 0 || session == 0 {
        return ProcessInventory {
            incomplete: true,
            ..ProcessInventory::default()
        };
    }
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return ProcessInventory {
            incomplete: true,
            ..ProcessInventory::default()
        };
    }
    let snapshot = Handle(snapshot);
    let module = unsafe { GetModuleHandleW(wide("ntdll.dll").as_ptr()) };
    let query = if module.is_null() {
        None
    } else {
        unsafe { GetProcAddress(module, c"NtQueryInformationProcess".as_ptr().cast()) }
            .map(|function| unsafe { std::mem::transmute::<_, QueryProcess>(function) })
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..PROCESSENTRY32W::default()
    };
    let mut result = ProcessInventory::default();
    let mut next = unsafe { Process32FirstW(snapshot.0, &mut entry) };
    while next != 0 {
        let name = unsafe { wide_string(entry.szExeFile.as_ptr()) }.to_ascii_lowercase();
        let candidates = match name.as_str() {
            "chrome.exe" => &[Browser::Chrome, Browser::Chromium][..],
            "chromium.exe" => &[Browser::Chromium],
            "msedge.exe" => &[Browser::Edge],
            "firefox.exe" => &[Browser::Firefox],
            _ => &[],
        };
        if !candidates.is_empty() {
            inspect_process(
                entry.th32ProcessID,
                session,
                &sid,
                candidates,
                query,
                &mut result,
            );
        }
        next = unsafe { Process32NextW(snapshot.0, &mut entry) };
    }
    result.incomplete = unsafe { GetLastError() } != ERROR_NO_MORE_FILES;
    result
}

fn inspect_process(
    pid: u32,
    session: u32,
    user: &str,
    candidates: &[Browser],
    query: Option<QueryProcess>,
    result: &mut ProcessInventory,
) {
    let mut process_session = 0;
    if unsafe { ProcessIdToSessionId(pid, &mut process_session) } == 0 || process_session != session
    {
        return;
    }
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    let unavailable = |result: &mut ProcessInventory, status| {
        result
            .unavailable
            .extend(candidates.iter().map(|browser| (*browser, status)));
    };
    if raw.is_null() {
        unavailable(result, status(unsafe { GetLastError() }));
        return;
    }
    let process = Handle(raw);
    match process_sid(process.0) {
        Ok(owner) if owner == user => {}
        Ok(_) => return,
        Err(_) => {
            unavailable(result, ProbeStatus::PermissionDenied);
            return;
        }
    }
    let executable = image_path(&process);
    let browser = if candidates.len() == 1 {
        candidates[0]
    } else if let Some(browser) = executable.as_deref().and_then(chrome_vendor) {
        browser
    } else {
        unavailable(result, ProbeStatus::Unknown);
        return;
    };
    let args = match query.map_or(Err(ProbeStatus::Unknown), |query| {
        command_line(&process, query)
    }) {
        Ok(args) => args,
        Err(status) => {
            result.launch_unavailable.push((browser, status));
            result.unavailable.push((browser, status));
            return;
        }
    };
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    if main_process(browser, &args) {
        result.processes.push(BrowserProcess {
            browser,
            executable,
            args: approved_arguments(browser, &args),
        });
    }
}

fn image_path(process: &Handle) -> Option<PathBuf> {
    let mut path = vec![0; 32768];
    let mut length = path.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process.0, 0, path.as_mut_ptr(), &mut length) } == 0 {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&path[..length as usize])))
}

fn chrome_vendor(path: &Path) -> Option<Browser> {
    let path = path.to_string_lossy().to_ascii_lowercase();
    if path.contains("\\google\\chrome") || path.contains("\\googlechromeportable\\") {
        Some(Browser::Chrome)
    } else if path.contains("\\chromium\\") || path.contains("\\chromiumportable\\") {
        Some(Browser::Chromium)
    } else {
        None
    }
}

fn command_line(process: &Handle, query: QueryProcess) -> Result<Vec<String>, ProbeStatus> {
    // Native process information class available on current Windows desktop versions.
    const PROCESS_COMMAND_LINE_INFORMATION: i32 = 60;
    let mut length = 0;
    unsafe {
        query(
            process.0,
            PROCESS_COMMAND_LINE_INFORMATION,
            null_mut(),
            0,
            &mut length,
        )
    };
    if !(std::mem::size_of::<UNICODE_STRING>() as u32..=128 * 1024).contains(&length) {
        return Err(ProbeStatus::Unknown);
    }
    let mut storage = vec![0u64; (length as usize).div_ceil(8)];
    let result = unsafe {
        query(
            process.0,
            PROCESS_COMMAND_LINE_INFORMATION,
            storage.as_mut_ptr().cast(),
            length,
            &mut length,
        )
    };
    if result < 0 {
        return Err(if result as u32 == 0xc0000022 {
            ProbeStatus::PermissionDenied
        } else {
            ProbeStatus::Unknown
        });
    }
    let value = unsafe { &*storage.as_ptr().cast::<UNICODE_STRING>() };
    let start = storage.as_ptr() as usize;
    let data = value.Buffer as usize;
    let bytes = usize::from(value.Length);
    if data < start
        || data.saturating_add(bytes) > start + std::mem::size_of_val(storage.as_slice())
        || !data.is_multiple_of(2)
        || !bytes.is_multiple_of(2)
        || bytes == 0
    {
        return Err(ProbeStatus::Unknown);
    }
    let mut command = unsafe { std::slice::from_raw_parts(value.Buffer, bytes / 2) }.to_vec();
    command.push(0);
    let mut count = 0;
    let args = unsafe { CommandLineToArgvW(command.as_ptr(), &mut count) };
    if args.is_null() {
        return Err(ProbeStatus::Unknown);
    }
    let strings = unsafe {
        let strings = std::slice::from_raw_parts(args, count as usize)
            .iter()
            .skip(1)
            .map(|arg| wide_string(*arg))
            .collect();
        LocalFree(args.cast());
        strings
    };
    Ok(strings)
}

pub(super) fn system(_: &Context) -> Vec<Observation> {
    let native = unsafe {
        let mut config = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
        if WinHttpGetIEProxyConfigForCurrentUser(&mut config) != 0 {
            let present = |text: *mut u16| !text.is_null() && *text != 0;
            let row = proxy_inputs(
                Source::SystemProxy,
                present(config.lpszProxy),
                present(config.lpszAutoConfigUrl),
                config.fAutoDetect != 0,
                present(config.lpszProxyBypass),
            );
            for buffer in [
                config.lpszProxy,
                config.lpszAutoConfigUrl,
                config.lpszProxyBypass,
            ] {
                if !buffer.is_null() {
                    GlobalFree(buffer.cast());
                }
            }
            row
        } else {
            Observation::new(Source::SystemProxy, status(GetLastError()))
        }
    };
    let settings = read_registry(
        r"Software\Microsoft\Windows\CurrentVersion\Internet Settings",
        &[
            "ProxyEnable",
            "ProxyServer",
            "ProxyOverride",
            "AutoConfigURL",
        ],
        false,
    );
    let persisted = match settings {
        Ok(value) if value.as_object().is_some_and(|value| !value.is_empty()) => {
            let present = |key: &str| {
                value[key]
                    .as_str()
                    .is_some_and(|text| !text.trim().is_empty())
            };
            let manual = value["ProxyEnable"]
                .as_u64()
                .is_some_and(|enabled| enabled != 0);
            let mut row = proxy_inputs(
                Source::SystemProxyRegistry,
                manual,
                present("AutoConfigURL"),
                false,
                present("ProxyOverride"),
            );
            row.proxy_endpoint_configured = present("ProxyServer");
            if !manual && !row.pac_configured {
                row.proxy = None;
            }
            row
        }
        Ok(_) => Observation::new(Source::SystemProxyRegistry, ProbeStatus::Absent),
        Err(status) => Observation::new(Source::SystemProxyRegistry, status),
    };
    let mut dns = Observation::new(Source::SystemDns, ProbeStatus::Unknown);
    if let Ok(interfaces) = crate::network::interfaces() {
        dns.dns_endpoint_configured = interfaces.iter().any(|interface| !interface.dns.is_empty());
        dns.status = if dns.dns_endpoint_configured {
            ProbeStatus::Observed
        } else {
            ProbeStatus::Absent
        };
    }
    vec![native, persisted, dns]
}
