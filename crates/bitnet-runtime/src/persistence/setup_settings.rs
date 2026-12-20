use super::{atomic_write, MAX_SETTINGS_BYTES};
use base64::prelude::{Engine as _, BASE64_STANDARD};
use bitnet_core::{AppError, ErrorCode, Settings};
use serde::{
    de::{self, Deserializer, MapAccess, SeqAccess, Visitor},
    Deserialize, Serialize,
};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::{
    fmt,
    fs::{self, File, Metadata},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

const MAX_BACKUP_BYTES: usize = MAX_SETTINGS_BYTES.div_ceil(3) * 4 + 1024;
const SETTINGS_FIELDS: &[&str] = &[
    "schema_version",
    "revision",
    "automatic",
    "paused",
    "selected_account",
    "blocked_accounts",
    "trusted_networks",
    "network_permissions",
    "profiles",
    "active_profile",
    "interface_id",
    "interface_ssid",
    "gateway",
    "status_interval_secs",
    "health_interval_secs",
    "retry_max_secs",
    "request_timeout_secs",
    "log_retention_days",
    "log_level",
    "history_retention_days",
    "language",
    "theme",
    "start_hidden",
    "user_autostart",
    "gui_autostart",
    "check_updates",
    "auto_update",
    "notify_errors",
    "health_targets",
    "ipv6_targets",
    "education_probes",
    "health_expectations",
    "rules",
];
const GATEWAY_FIELDS: &[&str] = &[
    "base_url",
    "ac_id",
    "timeout_secs",
    "request_ip",
    "dumb_terminal",
];
const PROFILE_FIELDS: &[&str] = &[
    "id",
    "name",
    "gateway",
    "interface_id",
    "interface_ssid",
    "account_id",
    "rules",
];
const RULE_FIELDS: &[&str] = &[
    "id",
    "name",
    "interface_id",
    "ssid",
    "gateway",
    "account_id",
    "ignore",
    "priority",
];
const PERMISSION_FIELDS: &[&str] = &[
    "fingerprint",
    "interface_id",
    "adapter_name",
    "ssid",
    "allowed",
];
const EDUCATION_FIELDS: &[&str] = &["id", "name", "url", "needs_challenge"];

/// Rollback token for one settings file under the installer's controller data lock.
pub struct SetupSettingsBackup {
    settings: PathBuf,
    previous_version: String,
    new_version: String,
    recorded: bool,
    interrupted: bool,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Record {
    previous_version: String,
    new_version: String,
    complete: bool,
    original: String,
}

impl Record {
    fn matches(&self, previous: &str, new: &str) -> bool {
        self.previous_version == previous && self.new_version == new
    }

    fn original_bytes(&self) -> Result<Vec<u8>, AppError> {
        BASE64_STANDARD
            .decode(&self.original)
            .ok()
            .filter(|bytes| bytes.len() <= MAX_SETTINGS_BYTES)
            .ok_or_else(|| invalid("安装设置备份格式无效"))
    }

    fn read(settings: &Path) -> Result<Option<Self>, AppError> {
        Self::read_at(&record_path(settings))
    }

    fn read_at(path: &Path) -> Result<Option<Self>, AppError> {
        let Some(bytes) = read_file(path, MAX_BACKUP_BYTES)? else {
            return Ok(None);
        };
        let record: Self =
            serde_json::from_slice(&bytes).map_err(|_| invalid("安装设置备份格式无效"))?;
        validate_versions(&record.previous_version, &record.new_version)?;
        Ok(Some(record))
    }

    fn write(&self, settings: &Path) -> Result<(), AppError> {
        atomic_write(&record_path(settings), &self.encode()?)
    }

    fn archive(self, settings: &Path) -> Result<(), AppError> {
        let bytes = self.encode()?;
        let prefix = if self.complete {
            archive_prefix(&self.new_version)
        } else {
            // An interrupted transaction is recovery material, never a committed
            // settings archive for the engine to retire on startup.
            format!(".settings.setup-interrupted-{}-", self.new_version)
        };
        let archive = settings.with_file_name(format!("{prefix}{:x}.json", Sha256::digest(&bytes)));
        match Self::read_at(&archive)? {
            Some(existing) if existing == self => Ok(()),
            Some(_) => Err(changed()),
            None => atomic_write(&archive, &bytes),
        }
    }

    fn encode(&self) -> Result<Vec<u8>, AppError> {
        serde_json::to_vec(self)
            .map_err(|_| AppError::new(ErrorCode::Internal, "无法编码安装设置备份"))
    }
}

/// The installer must hold the affected scope's engine lock and use the existing
/// protected configuration directory. Regular configuration reads do not migrate.
pub fn prepare_setup_settings(
    path: &Path,
    previous_version: &str,
    new_version: &str,
) -> Result<SetupSettingsBackup, AppError> {
    validate_versions(previous_version, new_version)?;
    if !path.is_absolute() {
        return Err(invalid("设置路径无效"));
    }
    let mut backup = SetupSettingsBackup {
        settings: path.to_owned(),
        previous_version: previous_version.to_owned(),
        new_version: new_version.to_owned(),
        recorded: false,
        interrupted: false,
    };
    let parent = path.parent().ok_or_else(|| invalid("设置路径无效"))?;
    if checked_metadata(parent)?.is_some_and(|metadata| !metadata.is_dir()) {
        return Err(invalid("设置目录无效"));
    }

    let existing = Record::read(path)?;
    let current = read_file(path, MAX_SETTINGS_BYTES)?;
    if let Some(record) = existing.as_ref().filter(|record| !record.complete) {
        let bytes = current.as_deref().ok_or_else(changed)?;
        let original = record.original_bytes()?;
        if record.matches(previous_version, new_version) {
            let normalized = normalized_settings(&original)?;
            if bytes == original || normalized.as_deref() == Some(bytes) {
                if bytes == original {
                    if let Some(bytes) = normalized {
                        atomic_write(path, &bytes)?;
                    }
                }
                backup.recorded = true;
                return Ok(backup);
            }
        }
        // MSI may have committed one component before setup stopped. A later
        // retry may see the old version, the target version or no registration
        // after uninstall. Validate the live settings before replacing any record.
        if (!previous_version.is_empty()
            && previous_version != record.previous_version
            && previous_version != record.new_version)
            || semver::Version::parse(new_version).ok()
                < semver::Version::parse(&record.new_version).ok()
        {
            return Err(changed());
        }
        backup.interrupted = true;
    }
    let changes = current
        .as_deref()
        .map(normalized_settings)
        .transpose()?
        .flatten();
    if let Some(record) = existing {
        record.archive(path)?;
        if current.is_none() {
            remove_record(&record_path(path))?;
        }
    }
    if let Some(original) = current {
        Record {
            previous_version: previous_version.to_owned(),
            new_version: new_version.to_owned(),
            complete: false,
            original: BASE64_STANDARD.encode(&original),
        }
        .write(path)?;
        if let Some(bytes) = changes {
            atomic_write(path, &bytes)?;
        }
        backup.recorded = true;
    }
    Ok(backup)
}

impl SetupSettingsBackup {
    pub fn archived_interrupted_install(&self) -> bool {
        self.interrupted
    }

    /// Restores the original bytes before the coordinator commits the transaction.
    /// The affected scope's engine must be stopped and its lock held.
    pub fn restore(self) -> Result<(), AppError> {
        if !self.recorded {
            return Ok(());
        }
        let record = Record::read(&self.settings)?
            .filter(|record| {
                !record.complete && record.matches(&self.previous_version, &self.new_version)
            })
            .ok_or_else(changed)?;
        let original = record.original_bytes()?;
        let current = read_file(&self.settings, MAX_SETTINGS_BYTES)?.ok_or_else(changed)?;
        if current != original {
            if normalized_settings(&original)?.as_deref() != Some(&current) {
                return Err(changed());
            }
            atomic_write(&self.settings, &original)?;
        }
        remove_record(&record_path(&self.settings))?;
        Ok(())
    }
}

/// Marks the transaction after all applicable installation phases have succeeded.
/// The installer continues to own its setup lock; the replacement engine may run.
pub fn mark_setup_settings_complete(
    path: &Path,
    previous_version: &str,
    new_version: &str,
) -> Result<(), AppError> {
    validate_versions(previous_version, new_version)?;
    let Some(mut record) = Record::read(path)? else {
        return Ok(());
    };
    if !record.matches(previous_version, new_version) {
        return Err(changed());
    }
    if !record.complete {
        record.complete = true;
        record.write(path)?;
    }
    Ok(())
}

pub(crate) fn has_setup_settings_backup(
    path: &Path,
    running_version: &str,
) -> Result<bool, AppError> {
    Ok(
        Record::read(path)?.is_some_and(|record| record.new_version == running_version)
            || !archives_for_version(path, running_version)?.is_empty(),
    )
}

pub(crate) fn setup_settings_ready(path: &Path, running_version: &str) -> Result<bool, AppError> {
    Ok(Record::read(path)?
        .is_some_and(|record| record.complete && record.new_version == running_version)
        || !archives_for_version(path, running_version)?.is_empty())
}

/// Called by the running engine after confirming native network subscription,
/// credentials and its own authenticated IPC in the corresponding scope.
pub(crate) fn accept_setup_settings(path: &Path, running_version: &str) -> Result<bool, AppError> {
    let mut retired = false;
    if Record::read(path)?
        .is_some_and(|record| record.complete && record.new_version == running_version)
    {
        remove_record(&record_path(path))?;
        retired = true;
    }
    for archive in archives_for_version(path, running_version)? {
        if Record::read_at(&archive)?
            .is_some_and(|record| record.complete && record.new_version == running_version)
        {
            remove_record(&archive)?;
            retired = true;
        }
    }
    Ok(retired)
}

fn record_path(settings: &Path) -> PathBuf {
    settings.with_file_name(".settings.setup.json")
}

fn archive_prefix(version: &str) -> String {
    format!(".settings.setup-archive-{version}-")
}

fn archives_for_version(settings: &Path, version: &str) -> Result<Vec<PathBuf>, AppError> {
    let parent = settings.parent().ok_or_else(|| invalid("设置路径无效"))?;
    let files = match fs::read_dir(parent) {
        Ok(files) => files,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(unavailable("无法读取安装设置备份目录")),
    };
    let prefix = archive_prefix(version);
    let mut archives = Vec::new();
    for file in files {
        let file = file.map_err(|_| unavailable("无法读取安装设置备份目录"))?;
        let name = file.file_name();
        if name.to_str().is_some_and(|name| {
            name.strip_prefix(&prefix)
                .and_then(|name| name.strip_suffix(".json"))
                .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        }) {
            archives.push(file.path());
        }
    }
    Ok(archives)
}

fn validate_versions(previous: &str, new: &str) -> Result<(), AppError> {
    let valid = |version: &str| version.len() <= 96 && semver::Version::parse(version).is_ok();
    if (previous.is_empty() || valid(previous)) && valid(new) {
        Ok(())
    } else {
        Err(invalid("安装设置备份的版本无效"))
    }
}

fn remove_record(record: &Path) -> Result<(), AppError> {
    fs::remove_file(record).map_err(|_| unavailable("无法清理安装设置备份"))
}

fn changed() -> AppError {
    AppError::new(ErrorCode::Busy, "设置在安装期间已变化，已保留安装设置备份")
}

fn invalid(message: &str) -> AppError {
    AppError::new(ErrorCode::InvalidInput, message)
}

fn unavailable(message: &str) -> AppError {
    AppError::new(ErrorCode::Unavailable, message)
}

fn checked_metadata(path: &Path) -> Result<Option<Metadata>, AppError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(unavailable("无法读取安装设置文件")),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(invalid("安装设置文件指向其他位置"));
        }
    }
    if metadata.file_type().is_symlink() {
        return Err(invalid("安装设置文件指向其他位置"));
    }
    Ok(Some(metadata))
}

fn read_file(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, AppError> {
    let Some(metadata) = checked_metadata(path)? else {
        return Ok(None);
    };
    if !metadata.is_file() || metadata.len() > limit as u64 {
        return Err(invalid("安装设置文件无效或过大"));
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(limit as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| unavailable("无法读取安装设置文件"))?;
    if bytes.len() > limit {
        return Err(invalid("安装设置文件无效或过大"));
    }
    Ok(Some(bytes))
}

fn normalized_settings(bytes: &[u8]) -> Result<Option<Vec<u8>>, AppError> {
    let UniqueValue(mut value) =
        serde_json::from_slice(bytes).map_err(|_| invalid("设置无法读取，原文件已保留"))?;
    let settings = value
        .as_object_mut()
        .ok_or_else(|| invalid("设置无法读取，原文件已保留"))?;
    if settings.get("schema_version").is_some_and(|version| {
        version.as_u64() != Some(u64::from(Settings::default().schema_version))
    }) {
        return Err(AppError::new(ErrorCode::Incompatible, "不支持的配置版本"));
    }

    let mut changed = retain_fields(settings, SETTINGS_FIELDS);
    changed |= trim_gateway(settings.get_mut("gateway"));
    changed |= trim_records(settings.get_mut("rules"), |rule| {
        retain_fields(rule, RULE_FIELDS)
    });
    changed |= trim_records(settings.get_mut("profiles"), |profile| {
        let mut changed = retain_fields(profile, PROFILE_FIELDS);
        changed |= trim_gateway(profile.get_mut("gateway"));
        changed |= trim_records(profile.get_mut("rules"), |rule| {
            retain_fields(rule, RULE_FIELDS)
        });
        changed
    });
    changed |= trim_records(settings.get_mut("network_permissions"), |permission| {
        retain_fields(permission, PERMISSION_FIELDS)
    });
    changed |= trim_records(settings.get_mut("education_probes"), |probe| {
        retain_fields(probe, EDUCATION_FIELDS)
    });
    // Probe expectations are keyed by user-supplied URLs, not field names.
    let typed: Settings =
        serde_json::from_value(value.clone()).map_err(|_| invalid("设置无法读取，原文件已保留"))?;
    typed.validate()?;
    if !changed {
        return Ok(None);
    }
    let bytes = serde_json::to_vec_pretty(&value)
        .map_err(|_| AppError::new(ErrorCode::Internal, "无法编码安装设置"))?;
    if bytes.len() > MAX_SETTINGS_BYTES {
        return Err(invalid("整理后的设置文件过大，原文件已保留"));
    }
    Ok(Some(bytes))
}

fn retain_fields(object: &mut Map<String, Value>, fields: &[&str]) -> bool {
    let count = object.len();
    object.retain(|name, _| fields.contains(&name.as_str()));
    object.len() != count
}

fn trim_gateway(value: Option<&mut Value>) -> bool {
    value
        .and_then(Value::as_object_mut)
        .is_some_and(|gateway| retain_fields(gateway, GATEWAY_FIELDS))
}

fn trim_records(
    value: Option<&mut Value>,
    mut trim: impl FnMut(&mut Map<String, Value>) -> bool,
) -> bool {
    let mut changed = false;
    if let Some(records) = value.and_then(Value::as_array_mut) {
        for record in records.iter_mut().filter_map(Value::as_object_mut) {
            changed |= trim(record);
        }
    }
    changed
}

/// Deserialize without allowing a duplicate key to choose a new settings value.
struct UniqueValue(Value);

impl<'de> Deserialize<'de> for UniqueValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(UniqueVisitor).map(Self)
    }
}

struct UniqueVisitor;

impl<'de> Visitor<'de> for UniqueVisitor {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value without duplicate keys")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Value, M::Error> {
        let mut values = Map::new();
        while let Some((key, UniqueValue(value))) = map.next_entry::<String, UniqueValue>()? {
            if values.insert(key, value).is_some() {
                return Err(de::Error::custom("duplicate key"));
            }
        }
        Ok(Value::Object(values))
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Value, S::Error> {
        let mut values = Vec::new();
        while let Some(UniqueValue(value)) = seq.next_element()? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Value, E> {
        Ok(Value::from(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TestSettings(PathBuf);

    impl TestSettings {
        fn create() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/setup-settings-tests")
                .join(format!(
                    "{}-{}-{}",
                    std::process::id(),
                    bitnet_core::now_ms(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
            fs::create_dir_all(&directory).unwrap();
            Self(directory.join("settings.json"))
        }
    }

    impl Drop for TestSettings {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
            let _ = fs::remove_file(record_path(&self.0));
            let _ = fs::remove_dir(self.0.parent().unwrap());
        }
    }

    #[test]
    fn trims_obsolete_fields_and_keeps_optional_known_values() {
        let file = TestSettings::create();
        let fingerprint = "a".repeat(64);
        let original = serde_json::to_vec(&serde_json::json!({
            "obsolete": true,
            "interface_id": "adapter",
            "interface_ssid": "BIT-web",
            "gateway": {
                "request_ip": "10.1.2.3",
                "dumb_terminal": true,
                "obsolete": "removed"
            },
            "education_probes": [{
                "id": "one",
                "name": "One",
                "url": "https://education.example",
                "needs_challenge": true,
                "obsolete": true
            }],
            "network_permissions": [{
                "fingerprint": fingerprint,
                "interface_id": "adapter",
                "adapter_name": "WLAN",
                "ssid": "BIT-web",
                "allowed": true,
                "obsolete": 1
            }],
            "health_targets": ["https://check.example"],
            "health_expectations": {"https://check.example": {"body_contains": "OK"}},
            "profiles": [{
                "id": "campus",
                "name": "Campus",
                "gateway": {"timeout_secs": 15, "obsolete": true},
                "interface_id": "adapter",
                "interface_ssid": "BIT-web",
                "rules": [{"id": "rule", "name": "Rule", "ignore": false, "priority": 1,
                           "obsolete": true}],
                "obsolete": true
            }],
        }))
        .unwrap();
        fs::write(&file.0, &original).unwrap();

        let backup = prepare_setup_settings(&file.0, "0.2.4", "0.2.5").unwrap();
        let normalized = fs::read_to_string(&file.0).unwrap();
        assert!(!normalized.contains("obsolete"));
        let typed = super::super::read_settings(&file.0).unwrap();
        assert_eq!(typed.gateway.request_ip.unwrap().to_string(), "10.1.2.3");
        assert!(typed.gateway.dumb_terminal);
        assert_eq!(typed.interface_ssid.as_deref(), Some("BIT-web"));
        assert_eq!(typed.profiles[0].interface_ssid.as_deref(), Some("BIT-web"));
        assert!(typed.network_permissions[0].allowed);
        assert!(typed.education_probes[0].needs_challenge);
        assert_eq!(
            typed.health_expectations["https://check.example"],
            bitnet_core::HealthExpect::BodyContains("OK".into())
        );
        assert!(!setup_settings_ready(&file.0, "0.2.5").unwrap());
        backup.restore().unwrap();
        assert_eq!(fs::read(&file.0).unwrap(), original);
        assert!(!has_setup_settings_backup(&file.0, "0.2.5").unwrap());
    }

    #[test]
    fn invalid_settings_leave_the_original_untouched() {
        for raw in [
            r#"{"schema_version":2,"obsolete":true}"#,
            r#"{"obsolete":true,"status_interval_secs":1}"#,
            r#"{"obsolete":true,"automatic":true,"automatic":false}"#,
            r#"{"gateway":{"obsolete":true,"timeout_secs":"invalid"}}"#,
        ] {
            let file = TestSettings::create();
            fs::write(&file.0, raw).unwrap();
            assert!(prepare_setup_settings(&file.0, "0.2.4", "0.2.5").is_err());
            assert_eq!(fs::read(&file.0).unwrap(), raw.as_bytes());
            assert!(!has_setup_settings_backup(&file.0, "0.2.5").unwrap());
        }
    }

    #[test]
    fn only_the_committed_target_can_retire_a_backup() {
        let file = TestSettings::create();
        fs::write(&file.0, b" { \"obsolete\": true }\n").unwrap();
        let _backup = prepare_setup_settings(&file.0, "0.2.4", "0.2.5").unwrap();
        assert!(!accept_setup_settings(&file.0, "0.2.5").unwrap());
        mark_setup_settings_complete(&file.0, "0.2.4", "0.2.5").unwrap();
        assert!(!accept_setup_settings(&file.0, "0.2.4").unwrap());
        assert!(accept_setup_settings(&file.0, "0.2.5").unwrap());
        assert!(!has_setup_settings_backup(&file.0, "0.2.5").unwrap());
    }

    #[test]
    fn interrupted_install_preserves_live_settings_on_repair_reinstall_and_upgrade() {
        for (installed, target) in [
            ("0.3.3", "0.3.3"),
            ("", "0.3.3"),
            ("0.3.3", "0.3.4"),
            ("0.3.2", "0.3.3"),
        ] {
            let file = TestSettings::create();
            let original = br#"{"obsolete":true}"#;
            fs::write(&file.0, original).unwrap();
            prepare_setup_settings(&file.0, "0.3.2", "0.3.3").unwrap();
            let edited = br#"{"language":"en"}"#;
            fs::write(&file.0, edited).unwrap();
            let backup = prepare_setup_settings(&file.0, installed, target).unwrap();
            assert!(backup.archived_interrupted_install());
            assert_eq!(fs::read(&file.0).unwrap(), edited);
            let archive = fs::read_dir(file.0.parent().unwrap())
                .unwrap()
                .flatten()
                .find(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with(".settings.setup-interrupted-")
                })
                .unwrap()
                .path();
            let saved = Record::read_at(&archive).unwrap().unwrap();
            assert_eq!(saved.original_bytes().unwrap(), original);
            assert!(!saved.complete);
            assert!(!setup_settings_ready(&file.0, target).unwrap());
            mark_setup_settings_complete(&file.0, installed, target).unwrap();
            assert!(accept_setup_settings(&file.0, target).unwrap());
            assert!(archive.exists());
            fs::remove_file(archive).unwrap();
        }
    }

    #[test]
    fn interrupted_install_rejects_unsafe_retries_before_changing_the_backup() {
        let file = TestSettings::create();
        fs::write(&file.0, b"{}").unwrap();
        prepare_setup_settings(&file.0, "0.3.2", "0.3.3").unwrap();
        let backup = record_path(&file.0);
        let saved = fs::read(&backup).unwrap();
        assert!(prepare_setup_settings(&file.0, "0.3.1", "0.3.4").is_err());
        assert!(prepare_setup_settings(&file.0, "", "0.3.1").is_err());
        fs::write(&file.0, b"broken").unwrap();
        assert!(prepare_setup_settings(&file.0, "", "0.3.4").is_err());
        fs::remove_file(&file.0).unwrap();
        assert!(prepare_setup_settings(&file.0, "", "0.3.4").is_err());
        assert_eq!(fs::read(&backup).unwrap(), saved);
    }

    #[test]
    fn rollback_checks_for_a_later_settings_write() {
        let file = TestSettings::create();
        fs::write(&file.0, b"{\"obsolete\":true}").unwrap();
        let backup = prepare_setup_settings(&file.0, "0.2.4", "0.2.5").unwrap();
        let edited = b"{\"language\":\"en\"}";
        fs::write(&file.0, edited).unwrap();
        assert!(backup.restore().is_err());
        assert_eq!(fs::read(&file.0).unwrap(), edited);
        assert!(has_setup_settings_backup(&file.0, "0.2.5").unwrap());
    }
}
