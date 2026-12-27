use super::{
    file_modified, read_json, Browser, Context, Observation, ProbeStatus, Profile,
    ProfileSelection, ProxyMode, SecureDnsMode, Source,
};
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

const MAX_PROFILES: usize = 16;
const MAX_ROOTS: usize = 12;

pub(super) fn collect(browser: Browser, context: &Context, observations: &mut Vec<Observation>) {
    let defaults = default_roots(browser, context);
    let mut roots = Vec::new();
    for process in context
        .processes
        .iter()
        .filter(|item| item.browser == browser)
    {
        if switch(&process.args, "type").is_some() {
            continue;
        }
        let launch = launch_observation(&process.args);
        let profile = switch(&process.args, "profile-directory")
            .filter(|name| safe_profile_name(name))
            .map(str::to_owned);
        let root = match switch(&process.args, "user-data-dir") {
            Some(path) => Some(PathBuf::from(path)).filter(|path| path.is_absolute()),
            None if profile.is_some() => unique_default_root(context, &defaults),
            None => None,
        };
        if let Some(root) = root {
            add_root(&mut roots, root, profile);
        }
        observations.push(launch);
    }
    for root in defaults {
        add_root(&mut roots, root, None);
    }
    let disk_start = observations.len();
    let mut next_index = 1;
    for (root, launch_profile) in roots {
        collect_root(
            context,
            &root,
            launch_profile.as_deref(),
            &mut next_index,
            observations,
        );
    }
    if observations.len() == disk_start {
        observations.push(Observation::new(Source::ProfileIndex, ProbeStatus::Absent));
    }
    collect_policies(browser, observations);
}

fn unique_default_root(context: &Context, defaults: &[PathBuf]) -> Option<PathBuf> {
    let mut roots = defaults
        .iter()
        .filter(|path| context.user_path(path).is_ok());
    let first = roots.next()?;
    roots.next().is_none().then(|| first.clone())
}

fn add_root(roots: &mut Vec<(PathBuf, Option<String>)>, path: PathBuf, profile: Option<String>) {
    if let Some((_, known_profile)) = roots.iter_mut().find(|(known_path, _)| *known_path == path) {
        if known_profile.is_none() {
            *known_profile = profile;
        }
    } else if roots.len() < MAX_ROOTS {
        roots.push((path, profile));
    }
}

fn collect_root(
    context: &Context,
    root: &Path,
    launch_profile: Option<&str>,
    next_index: &mut u16,
    observations: &mut Vec<Observation>,
) {
    let local_state = match context.user_path(root) {
        Ok(path) => path.join("Local State"),
        Err(ProbeStatus::Absent) => return,
        Err(status) => {
            observations.push(Observation::new(Source::ProfileIndex, status));
            return;
        }
    };
    let state = match read_user_json(context, &local_state) {
        Ok((path, value)) => {
            observations.push(disk_observation(Source::LocalState, &path, &value));
            Some(value)
        }
        Err(status) => {
            observations.push(Observation::new(Source::LocalState, status));
            None
        }
    };
    let profiles = profile_candidates(state.as_ref(), launch_profile);
    for (name, selection) in profiles {
        let profile = Profile {
            index: *next_index,
            selection,
        };
        *next_index += 1;
        let path = root.join(name).join("Preferences");
        let mut observation = match read_user_json(context, &path) {
            Ok((path, value)) => disk_observation(Source::Preferences, &path, &value),
            Err(status) => Observation::new(Source::Preferences, status),
        };
        observation.profile = Some(profile);
        observations.push(observation);
    }
}

fn read_user_json(context: &Context, path: &Path) -> Result<(PathBuf, Value), ProbeStatus> {
    let path = context.user_path(path)?;
    let value = read_json(&path)?;
    Ok((path, value))
}

fn profile_candidates(
    state: Option<&Value>,
    launch_profile: Option<&str>,
) -> Vec<(String, ProfileSelection)> {
    let mut candidates = Vec::new();
    let mut add = |name: &str, selection| {
        if candidates.len() < MAX_PROFILES
            && safe_profile_name(name)
            && !candidates
                .iter()
                .any(|(existing, _): &(String, ProfileSelection)| existing == name)
        {
            candidates.push((name.to_owned(), selection));
        }
    };
    if let Some(name) = launch_profile {
        add(name, ProfileSelection::LaunchCandidate);
    }
    if let Some(state) = state {
        if let Some(name) = state.pointer("/profile/last_used").and_then(Value::as_str) {
            add(name, ProfileSelection::LastUsed);
        }
        if let Some(names) = state
            .pointer("/profile/last_active_profiles")
            .and_then(Value::as_array)
        {
            for name in names.iter().filter_map(Value::as_str) {
                add(name, ProfileSelection::Candidate);
            }
        }
        if let Some(cache) = state
            .pointer("/profile/info_cache")
            .and_then(Value::as_object)
        {
            for name in cache.keys() {
                add(name, ProfileSelection::Candidate);
            }
        }
    }
    if candidates.is_empty() {
        candidates.push(("Default".to_owned(), ProfileSelection::DefaultCandidate));
    }
    candidates
}

fn safe_profile_name(value: &str) -> bool {
    let mut components = Path::new(value).components();
    matches!(components.next(), Some(Component::Normal(part)) if part == value)
        && components.next().is_none()
        && !value.contains([':', '/', '\\'])
        && !value.ends_with(['.', ' '])
}

fn switch<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .take_while(|argument| argument.as_str() != "--")
        .filter_map(|argument| {
            let flag = argument.strip_prefix("--")?;
            let (key, value) = flag.split_once('=').unwrap_or((flag, ""));
            (key == name).then_some(value)
        })
        .last()
}

fn launch_observation(args: &[String]) -> Observation {
    let mut item = Observation::new(
        Source::LaunchFlags,
        if args.is_empty() {
            ProbeStatus::Unknown
        } else {
            ProbeStatus::Absent
        },
    );
    item.pac_configured = present_string(switch(args, "proxy-pac-url"));
    item.proxy_endpoint_configured = present_string(switch(args, "proxy-server"));
    item.bypass_configured = present_string(switch(args, "proxy-bypass-list"));
    item.proxy = if switch(args, "no-proxy-server").is_some() {
        Some(ProxyMode::Direct)
    } else if switch(args, "proxy-pac-url").is_some() {
        Some(ProxyMode::Pac)
    } else if switch(args, "proxy-auto-detect").is_some() {
        Some(ProxyMode::AutoDetect)
    } else if switch(args, "proxy-server").is_some() {
        Some(ProxyMode::Manual)
    } else {
        None
    };
    if item.proxy.is_some() || item.bypass_configured {
        item.status = ProbeStatus::Observed;
    }
    item
}

fn disk_observation(source: Source, path: &Path, value: &Value) -> Observation {
    let mut item = Observation::new(source, ProbeStatus::Absent);
    item.modified = file_modified(path);
    item.proxy = value
        .pointer("/proxy/mode")
        .map(|mode| proxy_mode(mode.as_str()));
    item.secure_dns = value
        .pointer("/dns_over_https/mode")
        .map(|mode| dns_mode(mode.as_str()));
    item.proxy_endpoint_configured =
        present_string(value.pointer("/proxy/server").and_then(Value::as_str));
    item.pac_configured = present_string(value.pointer("/proxy/pac_url").and_then(Value::as_str));
    item.bypass_configured =
        present_string(value.pointer("/proxy/bypass_list").and_then(Value::as_str));
    item.dns_endpoint_configured = present_string(
        value
            .pointer("/dns_over_https/templates")
            .and_then(Value::as_str),
    );
    mark_settings(&mut item);
    item
}

fn mark_settings(item: &mut Observation) {
    if item.proxy.is_some()
        || item.secure_dns.is_some()
        || item.proxy_endpoint_configured
        || item.pac_configured
        || item.bypass_configured
        || item.dns_endpoint_configured
    {
        item.status = ProbeStatus::Observed;
    }
}

fn present_string(value: Option<&str>) -> bool {
    value.is_some_and(|text| !text.trim().is_empty())
}

fn proxy_mode(value: Option<&str>) -> ProxyMode {
    match value {
        Some("direct") => ProxyMode::Direct,
        Some("system") => ProxyMode::System,
        Some("fixed_servers") => ProxyMode::Manual,
        Some("pac_script") => ProxyMode::Pac,
        Some("auto_detect") => ProxyMode::AutoDetect,
        _ => ProxyMode::Unknown,
    }
}

fn dns_mode(value: Option<&str>) -> SecureDnsMode {
    match value {
        Some("off") => SecureDnsMode::Off,
        Some("automatic") => SecureDnsMode::Automatic,
        Some("secure") => SecureDnsMode::Secure,
        _ => SecureDnsMode::Unknown,
    }
}

#[cfg(windows)]
fn default_roots(browser: Browser, context: &Context) -> Vec<PathBuf> {
    let Some(base) = &context.local_app_data else {
        return Vec::new();
    };
    let channels: &[&str] = match browser {
        Browser::Chrome => &["Chrome", "Chrome Beta", "Chrome Dev", "Chrome SxS"],
        Browser::Edge => &["Edge", "Edge Beta", "Edge Dev", "Edge SxS"],
        Browser::Chromium => &["Chromium"],
        _ => &[],
    };
    let base = match browser {
        Browser::Chrome => base.join("Google"),
        Browser::Edge => base.join("Microsoft"),
        _ => base.clone(),
    };
    channels
        .iter()
        .map(|channel| base.join(channel).join("User Data"))
        .collect()
}

#[cfg(target_os = "linux")]
fn default_roots(browser: Browser, context: &Context) -> Vec<PathBuf> {
    let fallback = context.home.as_ref().map(|path| path.join(".config"));
    let config = context.config_home.as_ref().or(fallback.as_ref());
    let base = match browser {
        Browser::Chrome | Browser::Chromium => context.chrome_config_home.as_ref().or(config),
        _ => config,
    };
    let channels: &[&str] = match browser {
        Browser::Chrome => &[
            "google-chrome",
            "google-chrome-beta",
            "google-chrome-unstable",
            "google-chrome-canary",
        ],
        Browser::Edge => &[
            "microsoft-edge",
            "microsoft-edge-beta",
            "microsoft-edge-dev",
        ],
        Browser::Chromium => &["chromium"],
        _ => &[],
    };
    let mut roots = Vec::new();
    if let Some(base) = base {
        roots.extend(channels.iter().map(|channel| base.join(channel)));
    }
    if let Some(home) = &context.home {
        match browser {
            Browser::Edge if fallback.as_ref() != config => {
                roots.extend(
                    channels
                        .iter()
                        .map(|channel| home.join(".config").join(channel)),
                );
            }
            Browser::Chromium => {
                roots.push(home.join("snap/chromium/common/chromium"));
                roots.push(home.join(".var/app/org.chromium.Chromium/config/chromium"));
            }
            _ => {}
        }
    }
    roots
}

#[cfg(target_os = "macos")]
fn default_roots(browser: Browser, context: &Context) -> Vec<PathBuf> {
    let Some(base) = context
        .home
        .as_ref()
        .map(|home| home.join("Library/Application Support"))
    else {
        return Vec::new();
    };
    let channels: &[&str] = match browser {
        Browser::Chrome => &[
            "Google/Chrome",
            "Google/Chrome Beta",
            "Google/Chrome Dev",
            "Google/Chrome Canary",
        ],
        Browser::Edge => &[
            "Microsoft Edge",
            "Microsoft Edge Beta",
            "Microsoft Edge Dev",
            "Microsoft Edge Canary",
        ],
        Browser::Chromium => &["Chromium"],
        _ => &[],
    };
    channels.iter().map(|channel| base.join(channel)).collect()
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn default_roots(_: Browser, _: &Context) -> Vec<PathBuf> {
    Vec::new()
}

const PROXY_POLICY_KEYS: &[&str] = &["ProxyMode", "ProxyServer", "ProxyPacUrl", "ProxyBypassList"];
const DNS_POLICY_KEYS: &[&str] = &["DnsOverHttpsMode", "DnsOverHttpsTemplates"];

fn policy_observations(source: Source, policies: &Value) -> Vec<Observation> {
    let mut result = Vec::new();
    let packed = policies.get("ProxySettings");
    if let Some(packed) = packed {
        let parsed = packed
            .as_str()
            .and_then(|value| serde_json::from_str(value).ok());
        let document = parsed.as_ref().unwrap_or(packed);
        let mut item = Observation::new(source, ProbeStatus::Unknown);
        apply_proxy_policy(&mut item, document);
        result.push(item);
    }
    let mut item = Observation::new(source, ProbeStatus::Absent);
    apply_proxy_policy(&mut item, policies);
    item.secure_dns = policies
        .get("DnsOverHttpsMode")
        .map(|mode| dns_mode(mode.as_str()));
    item.dns_endpoint_configured = present_string(
        policies
            .get("DnsOverHttpsTemplates")
            .and_then(Value::as_str),
    );
    mark_settings(&mut item);
    if result.is_empty() || item.status == ProbeStatus::Observed {
        result.push(item);
    }
    result
}

fn apply_proxy_policy(item: &mut Observation, policies: &Value) {
    item.proxy = policies
        .get("ProxyMode")
        .map(|mode| proxy_mode(mode.as_str()));
    item.proxy_endpoint_configured =
        present_string(policies.get("ProxyServer").and_then(Value::as_str));
    item.pac_configured = present_string(policies.get("ProxyPacUrl").and_then(Value::as_str));
    item.bypass_configured =
        present_string(policies.get("ProxyBypassList").and_then(Value::as_str));
    mark_settings(item);
}

#[cfg(windows)]
fn collect_policies(browser: Browser, observations: &mut Vec<Observation>) {
    use super::read_registry_view;
    use windows_sys::Win32::System::Registry::{KEY_WOW64_32KEY, KEY_WOW64_64KEY};

    let path = match browser {
        Browser::Chrome => r"SOFTWARE\Policies\Google\Chrome",
        Browser::Edge => r"SOFTWARE\Policies\Microsoft\Edge",
        Browser::Chromium => r"SOFTWARE\Policies\Chromium",
        _ => return,
    };
    let keys: Vec<_> = PROXY_POLICY_KEYS
        .iter()
        .chain(DNS_POLICY_KEYS)
        .copied()
        .chain(["ProxySettings"])
        .collect();
    for (machine, source) in [(true, Source::MachinePolicy), (false, Source::UserPolicy)] {
        for (path, source) in [
            (path.to_owned(), source),
            (format!("{path}\\Recommended"), Source::RecommendedPolicy),
        ] {
            let packed_path = format!("{path}\\ProxySettings");
            let read_view = |view| {
                (
                    read_registry_view(&path, &keys, machine, view),
                    read_registry_view(&packed_path, PROXY_POLICY_KEYS, machine, view),
                )
            };
            let native = read_view(KEY_WOW64_64KEY);
            let alternate = read_view(KEY_WOW64_32KEY);
            let conflict = registry_views_conflict(&native.0, &alternate.0)
                || registry_views_conflict(&native.1, &alternate.1);
            let views = if native == alternate {
                vec![native]
            } else {
                vec![native, alternate]
            };
            for (policies, packed) in views {
                let mut items = match policies {
                    Ok(policies) => policy_observations(source, &policies),
                    Err(status) => vec![Observation::new(source, status)],
                };
                match packed {
                    Ok(fields) if fields.as_object().is_some_and(|object| !object.is_empty()) => {
                        items.extend(policy_observations(
                            source,
                            &serde_json::json!({"ProxySettings": fields}),
                        ));
                    }
                    Err(status) if status != ProbeStatus::Absent => {
                        items.push(Observation::new(source, status));
                    }
                    _ => {}
                }
                observations.extend(items.into_iter().map(|mut item| {
                    if conflict && item.status == ProbeStatus::Observed {
                        item.status = ProbeStatus::Conflict;
                    }
                    item
                }));
            }
        }
    }
}

#[cfg(windows)]
fn registry_views_conflict(
    left: &Result<Value, ProbeStatus>,
    right: &Result<Value, ProbeStatus>,
) -> bool {
    matches!((left, right), (Ok(left), Ok(right)) if left.as_object().is_some_and(|keys| {
        keys.iter().any(|(key, value)| right.get(key).is_some_and(|other| value != other))
    }))
}

#[cfg(target_os = "linux")]
fn collect_policies(browser: Browser, observations: &mut Vec<Observation>) {
    let roots: &[&str] = match browser {
        Browser::Chrome => &["/etc/opt/chrome/policies"],
        Browser::Edge => &["/etc/opt/edge/policies"],
        Browser::Chromium => &["/etc/chromium/policies", "/etc/chromium-browser/policies"],
        _ => return,
    };
    for (directory, source) in [
        ("managed", Source::ManagedPolicy),
        ("recommended", Source::RecommendedPolicy),
    ] {
        let start = observations.len();
        for root in roots {
            read_policy_files(&Path::new(root).join(directory), source, observations);
        }
        if observations.len() == start {
            observations.push(Observation::new(source, ProbeStatus::Absent));
        }
    }
}

#[cfg(target_os = "linux")]
fn read_policy_files(directory: &Path, source: Source, observations: &mut Vec<Observation>) {
    use std::io::ErrorKind;

    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return,
        Err(error) => {
            let status = if error.kind() == ErrorKind::PermissionDenied {
                ProbeStatus::PermissionDenied
            } else {
                ProbeStatus::Unknown
            };
            observations.push(Observation::new(source, status));
            return;
        }
    };
    let mut paths: Vec<_> = entries
        .take(64)
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    paths.sort_unstable();
    let mut records = Vec::new();
    for path in paths {
        match read_json(&path) {
            Ok(policies) => records.push((path, policies)),
            Err(status) => observations.push(Observation::new(source, status)),
        }
    }
    for (path, policies) in &records {
        let conflict = records.iter().any(|(other_path, other)| {
            path != other_path
                && PROXY_POLICY_KEYS
                    .iter()
                    .chain(DNS_POLICY_KEYS)
                    .copied()
                    .chain(["ProxySettings"])
                    .any(|key| {
                        policies
                            .get(key)
                            .zip(other.get(key))
                            .is_some_and(|(a, b)| a != b)
                    })
        });
        for mut item in policy_observations(source, policies) {
            item.modified = file_modified(path);
            if conflict && item.status != ProbeStatus::Absent {
                item.status = ProbeStatus::Conflict;
            }
            observations.push(item);
        }
    }
}

#[cfg(target_os = "macos")]
fn collect_policies(browser: Browser, observations: &mut Vec<Observation>) {
    let domain = match browser {
        Browser::Chrome => c"com.google.Chrome",
        Browser::Edge => c"com.microsoft.Edge",
        Browser::Chromium => c"org.chromium.Chromium",
        _ => return,
    };
    let scalar_keys: Vec<_> = PROXY_POLICY_KEYS
        .iter()
        .chain(DNS_POLICY_KEYS)
        .copied()
        .collect();
    let Some((managed, user)) = mac_preferences::read(
        domain,
        &[("ProxySettings", PROXY_POLICY_KEYS)],
        &scalar_keys,
    ) else {
        observations.push(Observation::new(
            Source::ManagedPolicy,
            ProbeStatus::Unknown,
        ));
        return;
    };
    observations.extend(policy_observations(Source::ManagedPolicy, &managed));
    observations.extend(policy_observations(Source::UserPolicy, &user));
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn collect_policies(_: Browser, _: &mut Vec<Observation>) {}

#[cfg(target_os = "macos")]
pub(super) mod mac_preferences {
    use serde_json::{Map, Value};
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::ptr;

    type CfRef = *const c_void;
    const UTF8: u32 = 0x0800_0100;
    const SIGNED_64_NUMBER: isize = 4;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(allocator: CfRef, text: *const c_char, encoding: u32)
            -> CfRef;
        fn CFStringGetCString(value: CfRef, buffer: *mut c_char, len: isize, encoding: u32) -> u8;
        fn CFPreferencesCopyAppValue(key: CfRef, application: CfRef) -> CfRef;
        fn CFPreferencesAppValueIsForced(key: CfRef, application: CfRef) -> u8;
        fn CFGetTypeID(value: CfRef) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFBooleanGetTypeID() -> usize;
        fn CFNumberGetTypeID() -> usize;
        fn CFDictionaryGetTypeID() -> usize;
        fn CFBooleanGetValue(value: CfRef) -> u8;
        fn CFNumberGetValue(value: CfRef, kind: isize, result: *mut c_void) -> u8;
        fn CFDictionaryGetValue(dictionary: CfRef, key: CfRef) -> CfRef;
        fn CFRelease(value: CfRef);
    }

    struct OwnedCf(CfRef);

    impl OwnedCf {
        fn new(value: CfRef) -> Option<Self> {
            (!value.is_null()).then(|| Self(value))
        }

        fn string(text: &CStr) -> Option<Self> {
            // Core Foundation copies the NUL-terminated UTF-8 input synchronously.
            Self::new(unsafe { CFStringCreateWithCString(ptr::null(), text.as_ptr(), UTF8) })
        }
    }

    impl Drop for OwnedCf {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0) };
        }
    }

    pub(in crate::browser_detection) fn read(
        domain: &CStr,
        dictionaries: &[(&str, &[&str])],
        scalars: &[&str],
    ) -> Option<(Value, Value)> {
        let domain = OwnedCf::string(domain)?;
        let mut managed = Map::new();
        let mut user = Map::new();
        for (name, children) in dictionaries
            .iter()
            .map(|(name, children)| (*name, *children))
            .chain(scalars.iter().map(|name| (*name, &[][..])))
        {
            let key = OwnedCf::string(&CString::new(name).ok()?)?;
            let Some(value) = OwnedCf::new(unsafe { CFPreferencesCopyAppValue(key.0, domain.0) })
            else {
                continue;
            };
            let projected = if !children.is_empty()
                && unsafe { CFGetTypeID(value.0) == CFDictionaryGetTypeID() }
            {
                Value::Object(read_dictionary(value.0, children))
            } else {
                read_scalar(value.0).unwrap_or(Value::Null)
            };
            let destination = if unsafe { CFPreferencesAppValueIsForced(key.0, domain.0) } != 0 {
                &mut managed
            } else {
                &mut user
            };
            destination.insert(name.to_owned(), projected);
        }
        Some((Value::Object(managed), Value::Object(user)))
    }

    fn read_dictionary(dictionary: CfRef, children: &[&str]) -> Map<String, Value> {
        let mut entries = Map::new();
        for name in children {
            let Ok(text) = CString::new(*name) else {
                continue;
            };
            let Some(key) = OwnedCf::string(&text) else {
                continue;
            };
            let value = unsafe { CFDictionaryGetValue(dictionary, key.0) };
            if !value.is_null() {
                entries.insert(
                    (*name).to_owned(),
                    read_scalar(value).unwrap_or(Value::Null),
                );
            }
        }
        entries
    }

    fn read_scalar(value: CfRef) -> Option<Value> {
        // The retained preferences value keeps a child reference alive for the call.
        unsafe {
            let kind = CFGetTypeID(value);
            if kind == CFStringGetTypeID() {
                let mut buffer = [0 as c_char; 4096];
                if CFStringGetCString(value, buffer.as_mut_ptr(), buffer.len() as isize, UTF8) != 0
                {
                    return CStr::from_ptr(buffer.as_ptr())
                        .to_str()
                        .ok()
                        .map(|text| Value::String(text.to_owned()));
                }
            } else if kind == CFBooleanGetTypeID() {
                return Some(Value::Bool(CFBooleanGetValue(value) != 0));
            } else if kind == CFNumberGetTypeID() {
                let mut number = 0_i64;
                if CFNumberGetValue(value, SIGNED_64_NUMBER, ptr::from_mut(&mut number).cast()) != 0
                {
                    return Some(Value::from(number));
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn profile_candidates_use_history_without_untrusted_paths() {
        let state = json!({"profile": {
            "last_used": "Profile 2",
            "last_active_profiles": ["Profile 2", "Profile 3", "../another-user", ".. "],
            "info_cache": {"Default": {"name": "private@example.invalid"}, "C:stream": {}}
        }});
        assert_eq!(
            profile_candidates(Some(&state), Some("Profile 4")),
            [
                ("Profile 4".to_owned(), ProfileSelection::LaunchCandidate),
                ("Profile 2".to_owned(), ProfileSelection::LastUsed),
                ("Profile 3".to_owned(), ProfileSelection::Candidate),
                ("Default".to_owned(), ProfileSelection::Candidate),
            ]
        );
        assert_eq!(
            profile_candidates(None, None),
            [("Default".to_owned(), ProfileSelection::DefaultCandidate)]
        );
    }

    #[test]
    fn launch_flags_follow_chromium_order_and_exact_names() {
        let args = [
            "--proxy-server=http://username:password@proxy.test",
            "--proxy-auto-detect",
            "--proxy-pac-url=https://test.invalid/private.pac",
            "--no-proxy-server-like",
            "--",
            "--no-proxy-server",
        ]
        .map(str::to_owned);
        let launch = launch_observation(&args);
        assert_eq!(launch.proxy, Some(ProxyMode::Pac));
        assert!(launch.pac_configured && launch.proxy_endpoint_configured);
        let rendered = format!("{launch:?}");
        assert!(!rendered.contains("username"));
        assert!(!rendered.contains("private.pac"));
    }

    #[test]
    fn disk_evidence_marks_explicit_off_and_redacts_endpoints() {
        let observed = disk_observation(
            Source::LocalState,
            Path::new("fixture-nonexistent"),
            &json!({
                "proxy": {"mode": "fixed_servers", "server": "https://username:password@proxy.test",
                          "bypass_list": "internal.test"},
                "dns_over_https": {"mode": "off", "templates": "https://resolver.test/dns-query"}
            }),
        );
        assert_eq!(observed.status, ProbeStatus::Observed);
        assert_eq!(observed.proxy, Some(ProxyMode::Manual));
        assert_eq!(observed.secure_dns, Some(SecureDnsMode::Off));
        assert!(observed.bypass_configured && observed.dns_endpoint_configured);
        let rendered = format!("{observed:?}");
        assert!(!rendered.contains(".test"));
        let absent = disk_observation(
            Source::LocalState,
            Path::new("fixture-nonexistent"),
            &json!({}),
        );
        assert_eq!(absent.status, ProbeStatus::Absent);
        assert_eq!(absent.secure_dns, None);
    }

    #[test]
    fn packed_and_legacy_policy_inputs_remain_separate() {
        let items = policy_observations(
            Source::ManagedPolicy,
            &json!({
                "ProxySettings": "{\"ProxyMode\": \"direct\"}",
                "ProxyMode": "pac_script",
                "ProxyPacUrl": "data:,private",
                "DnsOverHttpsMode": "secure",
            }),
        );
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].proxy, Some(ProxyMode::Direct));
        assert_eq!(items[1].proxy, Some(ProxyMode::Pac));
        assert_eq!(items[1].secure_dns, Some(SecureDnsMode::Secure));
        assert!(!format!("{items:?}").contains("private"));
    }
}
