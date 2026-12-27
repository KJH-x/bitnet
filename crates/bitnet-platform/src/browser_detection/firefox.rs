use super::{
    file_modified, local_absolute_path, read_json, read_text, Browser, Context, Observation,
    ProbeStatus, Profile, ProfileSelection, ProxyMode, SecureDnsMode, Source,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

const MAX_PROFILES: usize = 32;

struct ProfileIndex<'a> {
    path: &'a str,
    name: Option<&'a str>,
    is_relative: bool,
    is_default: bool,
}

struct Candidate {
    path: PathBuf,
    names: Vec<String>,
    indices: Vec<(Source, Option<SystemTime>)>,
    selection: ProfileSelection,
}

pub(super) fn collect(context: &Context, observations: &mut Vec<Observation>) {
    let mut candidates = Vec::new();
    let launches = context
        .processes
        .iter()
        .filter(|process| process.browser == Browser::Firefox)
        .filter_map(|process| launch_profile(&process.args))
        .collect::<Vec<_>>();
    for launch in &launches {
        if let LaunchProfile::Path(path) = launch {
            if path.is_absolute() {
                if let Some(candidate) = candidate(context, &mut candidates, path.to_path_buf()) {
                    mark_launch(candidate);
                }
            } else {
                observations.push(Observation::new(Source::LaunchFlags, ProbeStatus::Unknown));
            }
        }
    }
    let before = observations.len();
    for root in profile_roots(context) {
        for (filename, source) in [
            ("profiles.ini", Source::ProfileIndex),
            ("installs.ini", Source::InstallIndex),
        ] {
            let path = root.join(filename);
            let index = context
                .user_path(&path)
                .and_then(|path| read_text(&path).map(|text| (text, file_modified(&path))));
            match index {
                Ok((text, modified)) => {
                    let records = profile_index(&text, filename == "installs.ini");
                    let mut found = false;
                    for record in records {
                        let Some(path) = index_path(&root, &record) else {
                            continue;
                        };
                        found = true;
                        if let Some(candidate) = candidate(context, &mut candidates, path) {
                            if let Some(name) = record.name {
                                candidate.names.push(name.to_owned());
                            }
                            if record.is_default
                                && matches!(candidate.selection, ProfileSelection::Candidate)
                            {
                                candidate.selection = ProfileSelection::DefaultCandidate;
                            }
                            if !candidate.indices.contains(&(source, modified)) {
                                candidate.indices.push((source, modified));
                            }
                        }
                    }
                    if !found {
                        let mut item = Observation::new(source, ProbeStatus::Absent);
                        item.modified = modified;
                        observations.push(item);
                    }
                }
                Err(ProbeStatus::Absent) => {}
                Err(status) => observations.push(Observation::new(source, status)),
            }
        }
    }
    if candidates.is_empty() && observations.len() == before {
        observations.push(Observation::new(Source::ProfileIndex, ProbeStatus::Absent));
    }

    for launch in launches {
        if let LaunchProfile::Name(name) = launch {
            let mut found = 0;
            for candidate in &mut candidates {
                if candidate.names.iter().any(|known_name| known_name == name) {
                    mark_launch(candidate);
                    found += 1;
                }
            }
            let status = match found {
                0 => Some(ProbeStatus::Unknown),
                1 => None,
                _ => Some(ProbeStatus::Conflict),
            };
            if let Some(status) = status {
                observations.push(Observation::new(Source::LaunchFlags, status));
            }
        }
    }

    for (index, candidate) in candidates.into_iter().enumerate() {
        let profile = Profile {
            index: (index + 1) as u16,
            selection: candidate.selection,
        };
        for (source, modified) in candidate.indices {
            let mut item = Observation::new(source, ProbeStatus::Observed);
            item.modified = modified;
            item.profile = Some(profile);
            observations.push(item);
        }
        for (filename, source) in [
            ("prefs.js", Source::Preferences),
            ("user.js", Source::UserPreferences),
        ] {
            let path = candidate.path.join(filename);
            let mut item = match context.user_path(&path) {
                Ok(path) => read_preferences(&path, source),
                Err(status) => Observation::new(source, status),
            };
            item.profile = Some(profile);
            observations.push(item);
        }
    }

    collect_policies(context, observations);
}

fn mark_launch(candidate: &mut Candidate) {
    if !matches!(candidate.selection, ProfileSelection::LaunchCandidate) {
        candidate.selection = ProfileSelection::LaunchCandidate;
        candidate.indices.push((Source::LaunchFlags, None));
    }
}

fn candidate<'a>(
    context: &Context,
    candidates: &'a mut Vec<Candidate>,
    path: PathBuf,
) -> Option<&'a mut Candidate> {
    let path = context.user_path(&path).unwrap_or(path);
    if let Some(index) = candidates
        .iter()
        .position(|candidate| candidate.path == path)
    {
        return candidates.get_mut(index);
    }
    if candidates.len() == MAX_PROFILES {
        return None;
    }
    candidates.push(Candidate {
        path,
        names: Vec::new(),
        indices: Vec::new(),
        selection: ProfileSelection::Candidate,
    });
    candidates.last_mut()
}

fn profile_roots(context: &Context) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let mut roots = context
            .roaming_app_data
            .iter()
            .map(|base| base.join("Mozilla/Firefox"))
            .collect::<Vec<_>>();
        if let Some(base) = &context.local_app_data {
            if let Ok(packages) = context.user_path(&base.join("Packages")) {
                if let Ok(entries) = std::fs::read_dir(packages) {
                    roots.extend(
                        entries
                            .take(256)
                            .flatten()
                            .filter(|entry| {
                                entry
                                    .file_name()
                                    .to_string_lossy()
                                    .to_ascii_lowercase()
                                    .starts_with("mozilla.firefox")
                            })
                            .map(|entry| entry.path().join("LocalCache/Roaming/Mozilla/Firefox")),
                    );
                }
            }
        }
        roots
    }
    #[cfg(target_os = "linux")]
    {
        let mut roots = Vec::new();
        if let Some(home) = &context.home {
            roots.extend(
                [
                    ".mozilla/firefox",
                    "snap/firefox/common/.mozilla/firefox",
                    "snap/firefox/common/.config/mozilla/firefox",
                    ".var/app/org.mozilla.firefox/.mozilla/firefox",
                    ".var/app/org.mozilla.firefox/config/mozilla/firefox",
                ]
                .map(|relative| home.join(relative)),
            );
        }
        let config_home = context
            .config_home
            .clone()
            .or_else(|| context.home.as_ref().map(|home| home.join(".config")));
        if let Some(config_home) = config_home {
            roots.push(config_home.join("mozilla/firefox"));
        }
        roots
    }
    #[cfg(target_os = "macos")]
    {
        context
            .home
            .iter()
            .map(|home| home.join("Library/Application Support/Firefox"))
            .collect()
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = context;
        Vec::new()
    }
}

fn profile_index(text: &str, installs: bool) -> Vec<ProfileIndex<'_>> {
    text.trim_start_matches('\u{feff}')
        .split_inclusive('\n')
        .fold(Vec::new(), |mut sections: Vec<Vec<&str>>, line| {
            let line = line.trim();
            if line.starts_with('[') {
                sections.push(vec![line]);
            } else if let Some(section) = sections.last_mut() {
                section.push(line);
            }
            sections
        })
        .into_iter()
        .filter_map(|lines| {
            let section = lines.first()?.strip_prefix('[')?.strip_suffix(']')?;
            let entries = lines
                .iter()
                .skip(1)
                .filter(|line| !line.starts_with([';', '#']))
                .filter_map(|line| line.split_once('='))
                .map(|(key, value)| (key.trim(), value.trim()))
                .collect::<BTreeMap<_, _>>();
            let profile = !installs
                && section.strip_prefix("Profile").is_some_and(|number| {
                    !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
                });
            if profile {
                return Some(ProfileIndex {
                    path: entries.get("Path")?,
                    name: entries.get("Name").copied(),
                    is_relative: match *entries.get("IsRelative")? {
                        "1" => true,
                        "0" => false,
                        _ => return None,
                    },
                    is_default: entries.get("Default") == Some(&"1"),
                });
            }
            let hash = if installs {
                section
            } else {
                section.strip_prefix("Install")?
            };
            if hash.is_empty() || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return None;
            }
            let path = entries.get("Default")?;
            Some(ProfileIndex {
                path,
                name: None,
                is_relative: !Path::new(path).is_absolute(),
                is_default: true,
            })
        })
        .take(MAX_PROFILES)
        .collect()
}

fn index_path(root: &Path, record: &ProfileIndex<'_>) -> Option<PathBuf> {
    let path = Path::new(record.path);
    if record.is_relative
        && !path.as_os_str().is_empty()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return Some(root.join(path));
    }
    if !record.is_relative && path.is_absolute() {
        return Some(path.to_owned());
    }
    None
}

enum LaunchProfile<'a> {
    Path(&'a Path),
    Name(&'a str),
}

fn launch_profile(args: &[String]) -> Option<LaunchProfile<'_>> {
    let mut args = args.iter().map(String::as_str);
    while let Some(argument) = args.next() {
        let (name, value) = argument
            .split_once('=')
            .map_or((argument, None), |(name, value)| (name, Some(value)));
        match name {
            "--" => return None,
            "-profile" | "--profile" => {
                let value = value.or_else(|| args.next())?;
                return Some(LaunchProfile::Path(Path::new(value)));
            }
            "-P" | "--P" => {
                return Some(LaunchProfile::Name(value.or_else(|| args.next())?));
            }
            _ => {}
        }
    }
    None
}

#[derive(Clone, Copy)]
enum PrefValue {
    Integer(i32),
    Boolean(bool),
    TextPresent(bool),
}

const PREF_KEYS: &[&str] = &[
    "network.proxy.type",
    "network.proxy.http",
    "network.proxy.ssl",
    "network.proxy.socks",
    "network.proxy.socks_version",
    "network.proxy.socks_remote_dns",
    "network.proxy.socks5_remote_dns",
    "network.proxy.no_proxies_on",
    "network.proxy.autoconfig_url",
    "network.trr.mode",
    "network.trr.uri",
    "network.trr.default_provider_uri",
];

type Preferences = BTreeMap<&'static str, PrefValue>;

fn read_preferences(path: &Path, source: Source) -> Observation {
    let mut item = match read_text(path) {
        Ok(text) => match parse_preferences(&text) {
            Some(prefs) => preference_observation(&prefs, source),
            None => Observation::new(source, ProbeStatus::Unknown),
        },
        Err(status) => Observation::new(source, status),
    };
    item.modified = file_modified(path);
    item
}

fn preference_observation(prefs: &Preferences, source: Source) -> Observation {
    let status = if prefs.is_empty() {
        ProbeStatus::Absent
    } else {
        ProbeStatus::Observed
    };
    let mut item = Observation::new(source, status);
    let int = |key| match prefs.get(key) {
        Some(PrefValue::Integer(value)) => Some(*value),
        _ => None,
    };
    let text_present = |key| matches!(prefs.get(key), Some(PrefValue::TextPresent(true)));
    item.proxy = prefs.get("network.proxy.type").map(|mode| match mode {
        PrefValue::Integer(0) => ProxyMode::Direct,
        PrefValue::Integer(1) => ProxyMode::Manual,
        PrefValue::Integer(2) => ProxyMode::Pac,
        PrefValue::Integer(4) => ProxyMode::AutoDetect,
        PrefValue::Integer(5) => ProxyMode::System,
        _ => ProxyMode::Unknown,
    });
    item.secure_dns = prefs.get("network.trr.mode").map(|mode| match mode {
        PrefValue::Integer(0) => SecureDnsMode::Default,
        PrefValue::Integer(2) => SecureDnsMode::First,
        PrefValue::Integer(3) => SecureDnsMode::Only,
        PrefValue::Integer(5) => SecureDnsMode::Off,
        _ => SecureDnsMode::Unknown,
    });
    item.pac_configured = text_present("network.proxy.autoconfig_url");
    item.bypass_configured = text_present("network.proxy.no_proxies_on");
    item.proxy_endpoint_configured = [
        "network.proxy.http",
        "network.proxy.ssl",
        "network.proxy.socks",
    ]
    .into_iter()
    .any(text_present);
    item.dns_endpoint_configured =
        text_present("network.trr.uri") || text_present("network.trr.default_provider_uri");
    let remote_dns = match int("network.proxy.socks_version") {
        Some(4) => prefs.get("network.proxy.socks_remote_dns"),
        Some(5) => prefs.get("network.proxy.socks5_remote_dns"),
        _ => None,
    };
    if let Some(PrefValue::Boolean(value)) = remote_dns {
        item.remote_dns = Some(*value);
    }
    item
}

fn parse_preferences(text: &str) -> Option<Preferences> {
    let mut parser = PrefParser(text.trim_start_matches('\u{feff}'));
    let mut prefs = Preferences::new();
    loop {
        parser.skip_trivia()?;
        if parser.0.is_empty() {
            return Some(prefs);
        }
        parser.literal("user_pref")?;
        parser.literal("(")?;
        let key = parser.string()?;
        parser.literal(",")?;
        let value = parser.value()?;
        parser.literal(")")?;
        parser.literal(";")?;
        if let Some(allowed) = PREF_KEYS.iter().find(|&&allowed| allowed == key) {
            prefs.insert(allowed, value);
        }
    }
}

struct PrefParser<'a>(&'a str);

impl PrefParser<'_> {
    fn skip_trivia(&mut self) -> Option<()> {
        loop {
            self.0 = self.0.trim_start();
            if self.0.starts_with("//") || self.0.starts_with('#') {
                self.0 = self.0.find('\n').map_or("", |end| &self.0[end + 1..]);
            } else if let Some(comment) = self.0.strip_prefix("/*") {
                self.0 = &comment[comment.find("*/")? + 2..];
            } else {
                return Some(());
            }
        }
    }

    fn literal(&mut self, token: &str) -> Option<()> {
        self.skip_trivia()?;
        self.0 = self.0.strip_prefix(token)?;
        Some(())
    }

    fn char(&mut self) -> Option<char> {
        let first = self.0.chars().next()?;
        self.0 = &self.0[first.len_utf8()..];
        Some(first)
    }

    fn hex(&mut self, length: usize) -> Option<u16> {
        let value = u16::from_str_radix(self.0.get(..length)?, 16).ok()?;
        self.0 = &self.0[length..];
        Some(value)
    }

    fn string(&mut self) -> Option<String> {
        self.skip_trivia()?;
        let quote = self.char()?;
        if quote != '"' && quote != '\'' {
            return None;
        }
        let mut value = String::new();
        loop {
            let next = self.char()?;
            if next == quote {
                return Some(value);
            }
            value.push(match next {
                '\n' | '\r' | '\0' => return None,
                '\\' => match self.char()? {
                    c @ ('\\' | '"' | '\'') => c,
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'v' => '\u{b}',
                    'x' => char::from_u32(u32::from(self.hex(2)?))?,
                    'u' => {
                        let first = self.hex(4)?;
                        if (0xd800..=0xdbff).contains(&first) {
                            self.0 = self.0.strip_prefix("\\u")?;
                            char::decode_utf16([first, self.hex(4)?]).next()?.ok()?
                        } else {
                            char::from_u32(u32::from(first))?
                        }
                    }
                    _ => return None,
                },
                value => value,
            });
        }
    }

    fn value(&mut self) -> Option<PrefValue> {
        self.skip_trivia()?;
        if self.0.starts_with(['"', '\'']) {
            return Some(PrefValue::TextPresent(!self.string()?.trim().is_empty()));
        }
        if let Some(rest) = self.0.strip_prefix("true") {
            self.0 = rest;
            return Some(PrefValue::Boolean(true));
        }
        if let Some(rest) = self.0.strip_prefix("false") {
            self.0 = rest;
            return Some(PrefValue::Boolean(false));
        }
        let digits = self
            .0
            .strip_prefix(['-', '+'])
            .unwrap_or(self.0)
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        let sign = usize::from(self.0.starts_with(['-', '+']));
        let (value, rest) = self.0.split_at(digits + sign);
        let value = value.parse().ok()?;
        self.0 = rest;
        Some(PrefValue::Integer(value))
    }
}

const PROXY_POLICY_KEYS: &[&str] = &[
    "Mode",
    "HTTPProxy",
    "SSLProxy",
    "SOCKSProxy",
    "Passthrough",
    "AutoConfigURL",
    "UseProxyForDNS",
];
const DNS_POLICY_KEYS: &[&str] = &["Enabled", "ProviderURL", "Fallback"];

fn text_present(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|text| !text.trim().is_empty())
}

fn policy_bool(value: Option<&Value>) -> Option<bool> {
    let value = value?;
    value.as_bool().or_else(|| match value.as_u64()? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    })
}

fn policy_observation(proxy: Option<&Value>, dns: Option<&Value>, source: Source) -> Observation {
    let proxy = proxy.unwrap_or(&Value::Null);
    let dns = dns.unwrap_or(&Value::Null);
    let has_values = PROXY_POLICY_KEYS.iter().any(|key| proxy.get(key).is_some())
        || DNS_POLICY_KEYS.iter().any(|key| dns.get(key).is_some());
    let status = if has_values {
        ProbeStatus::Observed
    } else {
        ProbeStatus::Absent
    };
    let mut item = Observation::new(source, status);
    item.proxy = proxy.get("Mode").map(|mode| match mode.as_str() {
        Some("none" | "direct") => ProxyMode::Direct,
        Some("manual") => ProxyMode::Manual,
        Some("autoConfig") => ProxyMode::Pac,
        Some("autoDetect") => ProxyMode::AutoDetect,
        Some("system") => ProxyMode::System,
        _ => ProxyMode::Unknown,
    });
    item.secure_dns = policy_bool(dns.get("Enabled")).map(|enabled| {
        if enabled {
            match policy_bool(dns.get("Fallback")) {
                Some(true) => SecureDnsMode::First,
                Some(false) => SecureDnsMode::Only,
                None => SecureDnsMode::Secure,
            }
        } else {
            SecureDnsMode::Off
        }
    });
    item.pac_configured = text_present(proxy.get("AutoConfigURL"));
    item.bypass_configured = text_present(proxy.get("Passthrough"));
    item.proxy_endpoint_configured = ["HTTPProxy", "SSLProxy", "SOCKSProxy"]
        .into_iter()
        .any(|key| text_present(proxy.get(key)));
    item.dns_endpoint_configured = text_present(dns.get("ProviderURL"));
    item.remote_dns = policy_bool(proxy.get("UseProxyForDNS"));
    item
}

fn preference_policy(policies: &Value) -> Preferences {
    PREF_KEYS
        .iter()
        .filter_map(|&key| {
            let input = policies.get("Preferences")?.get(key)?;
            let value = input.get("Value").unwrap_or(input);
            let value = match value {
                Value::Number(value) => PrefValue::Integer(value.as_i64()?.try_into().ok()?),
                Value::Bool(value) => PrefValue::Boolean(*value),
                Value::String(value) => PrefValue::TextPresent(!value.trim().is_empty()),
                _ => return None,
            };
            Some((key, value))
        })
        .collect()
}

fn collect_policy_file(path: &Path, source: Source, observations: &mut Vec<Observation>) -> bool {
    match read_json(path) {
        Ok(file) => {
            let modified = file_modified(path);
            let Some(policies) = file.get("policies").filter(|policies| policies.is_object())
            else {
                let mut item = Observation::new(source, ProbeStatus::Unknown);
                item.modified = modified;
                observations.push(item);
                return true;
            };
            let mut item =
                policy_observation(policies.get("Proxy"), policies.get("DNSOverHTTPS"), source);
            let prefs = preference_policy(policies);
            if prefs.is_empty() || !matches!(item.status, ProbeStatus::Absent) {
                item.modified = modified;
                observations.push(item);
            }
            if !prefs.is_empty() {
                let mut item = preference_observation(&prefs, source);
                item.modified = modified;
                observations.push(item);
            }
            true
        }
        Err(ProbeStatus::Absent) => false,
        Err(status) => {
            observations.push(Observation::new(source, status));
            true
        }
    }
}

fn collect_policies(context: &Context, observations: &mut Vec<Observation>) {
    #[cfg(windows)]
    {
        for (source, machine) in [(Source::MachinePolicy, true), (Source::UserPolicy, false)] {
            use super::read_registry;
            let proxy = read_registry(
                r"SOFTWARE\Policies\Mozilla\Firefox\Proxy",
                PROXY_POLICY_KEYS,
                machine,
            );
            let dns = read_registry(
                r"SOFTWARE\Policies\Mozilla\Firefox\DNSOverHTTPS",
                DNS_POLICY_KEYS,
                machine,
            );
            let mut failed = false;
            for value in [&proxy, &dns] {
                if let Err(status) = value {
                    if !matches!(status, ProbeStatus::Absent) {
                        observations.push(Observation::new(source, *status));
                        failed = true;
                    }
                }
            }
            let item = policy_observation(proxy.as_ref().ok(), dns.as_ref().ok(), source);
            if !failed || !matches!(item.status, ProbeStatus::Absent) {
                observations.push(item);
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        let path = Path::new("/etc/firefox/policies/policies.json");
        if !collect_policy_file(path, Source::MachinePolicy, observations) {
            observations.push(Observation::new(Source::MachinePolicy, ProbeStatus::Absent));
        }
    }
    #[cfg(target_os = "macos")]
    {
        use super::chromium::mac_preferences;

        if let Some((managed, user)) = mac_preferences::read(
            c"org.mozilla.firefox",
            &[
                ("Proxy", PROXY_POLICY_KEYS),
                ("DNSOverHTTPS", DNS_POLICY_KEYS),
            ],
            &[],
        ) {
            for (source, value) in [(Source::ManagedPolicy, managed), (Source::UserPolicy, user)] {
                observations.push(policy_observation(
                    value.get("Proxy"),
                    value.get("DNSOverHTTPS"),
                    source,
                ));
            }
        } else {
            observations.push(Observation::new(
                Source::ManagedPolicy,
                ProbeStatus::Unknown,
            ));
        }
    }

    let mut roots = installed_roots(context);
    roots.sort();
    roots.dedup();
    let mut found = false;
    for root in roots {
        if !local_absolute_path(&root) {
            continue;
        }
        let policy = root.join("distribution/policies.json");
        found |= collect_policy_file(&policy, Source::InstallationPolicy, observations);
    }
    if !found {
        observations.push(Observation::new(
            Source::InstallationPolicy,
            ProbeStatus::Absent,
        ));
    }
}

fn installed_roots(context: &Context) -> Vec<PathBuf> {
    let mut roots = context
        .processes
        .iter()
        .filter(|process| process.browser == Browser::Firefox)
        .filter_map(|process| process.executable.as_deref()?.parent())
        .filter(|directory| local_absolute_path(directory))
        .map(|directory| {
            #[cfg(target_os = "macos")]
            if directory.file_name().is_some_and(|name| name == "MacOS") {
                return directory.with_file_name("Resources");
            }
            directory.to_owned()
        })
        .take(MAX_PROFILES)
        .collect::<Vec<_>>();
    #[cfg(windows)]
    {
        roots.extend(
            ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
                .into_iter()
                .filter_map(std::env::var_os)
                .map(|base| PathBuf::from(base).join("Mozilla Firefox")),
        );
        if let Some(base) = &context.local_app_data {
            let root = base.join("Mozilla Firefox");
            if let Ok(root) = context.user_path(&root) {
                roots.push(root);
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        roots.extend(
            [
                "/usr/lib/firefox",
                "/usr/lib64/firefox",
                "/usr/lib/firefox-esr",
            ]
            .map(PathBuf::from),
        );
    }
    #[cfg(target_os = "macos")]
    {
        const APP: &str = "Firefox.app/Contents/Resources";
        roots.push(Path::new("/Applications").join(APP));
        if let Some(home) = &context.home {
            let root = home.join("Applications").join(APP);
            if let Ok(root) = context.user_path(&root) {
                roots.push(root);
            }
        }
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_firefox_pref_literals_without_retaining_endpoints() {
        assert!(parse_preferences(r#"user_pref("network\.proxy.type", 2);"#).is_none());

        let prefs = parse_preferences(
            r#"
                // user_pref("network.trr.mode", 3);
                # Header
                user_pref("network\x2eproxy.type", 1);
                user_pref("network.proxy.type", /* inline comment */ +2);
                user_pref("network.proxy.autoconfig_url", "http://name:secret@proxy.invalid/a");
                user_pref("network.proxy.no_proxies_on", "old.example");
                user_pref("network.proxy.no_proxies_on", "\t");
                user_pref("network.proxy.socks_version", 5);
                user_pref("network.proxy.socks5_remote_dns", true);
                user_pref("network.trr.mode", 0);
                user_pref("network.trr.uri", "https://dns.invalid/private");
                user_pref("other.string", "\uD83D\uDE00 \"literal\"");
            "#,
        )
        .expect("valid Firefox preferences");
        let item = preference_observation(&prefs, Source::Preferences);
        assert!(matches!(item.proxy, Some(ProxyMode::Pac)));
        assert!(matches!(item.secure_dns, Some(SecureDnsMode::Default)));
        assert_eq!(item.remote_dns, Some(true));
        assert!(item.pac_configured);
        assert!(item.dns_endpoint_configured);
        assert!(!item.bypass_configured);
        assert!(!prefs.contains_key("other.string"));
    }

    #[test]
    fn absent_and_explicit_disable_are_distinct() {
        let absent = parse_preferences(r#"user_pref("unrelated.pref", true);"#).unwrap();
        let disabled = parse_preferences(r#"user_pref("network.trr.mode", 5);"#).unwrap();
        let absent = preference_observation(&absent, Source::Preferences);
        let disabled = preference_observation(&disabled, Source::UserPreferences);
        assert!(matches!(absent.status, ProbeStatus::Absent));
        assert!(absent.secure_dns.is_none());
        assert!(matches!(disabled.secure_dns, Some(SecureDnsMode::Off)));
        assert!(parse_preferences(r#"if (false) { user_pref("network.trr.mode", 5); }"#).is_none());
    }

    #[test]
    fn detects_install_defaults_and_rejects_path_traversal() {
        let records = profile_index(
            "[InstallB31]\nDefault=Profiles/release\nLocked=1\n\n\
             [Profile0]\nName=release\nIsRelative=1\nPath=Profiles/release\nDefault=0\n\
             [Profile1]\nName=escape\nIsRelative=1\nPath=../other\n",
            false,
        );
        assert_eq!(records.len(), 3);
        let root = Path::new("firefox");
        assert_eq!(
            index_path(root, &records[0]).as_deref(),
            Some(root.join("Profiles/release").as_path())
        );
        assert!(records[0].is_default);
        assert_eq!(records[1].name, Some("release"));
        assert!(!records[1].is_default);
        assert!(index_path(root, &records[2]).is_none());
        let records = profile_index("[3AF]\nDefault=Profiles/release\nLocked=1\n", true);
        assert_eq!(records.len(), 1);
        assert!(records[0].is_default);
    }

    #[test]
    fn reads_firefox_policy_without_deriving_unset_fallback() {
        let policy = serde_json::json!({
            "Proxy": {"Mode": "autoConfig", "AutoConfigURL": "http://secret.invalid"},
            "DNSOverHTTPS": {"Enabled": true},
            "Preferences": {"network.trr.mode": {"Value": 5, "Status": "locked"}}
        });
        let item = policy_observation(
            policy.get("Proxy"),
            policy.get("DNSOverHTTPS"),
            Source::MachinePolicy,
        );
        let prefs = preference_observation(&preference_policy(&policy), Source::MachinePolicy);
        assert!(matches!(item.secure_dns, Some(SecureDnsMode::Secure)));
        assert!(matches!(item.proxy, Some(ProxyMode::Pac)));
        assert!(item.pac_configured);
        assert!(matches!(prefs.secure_dns, Some(SecureDnsMode::Off)));
    }
}
