//! Roll back only components that Windows Installer may have changed.
//! The journal is independent of the stage, which is removed on successful recovery.
use bitnet_core::{AppError, ErrorCode};
use bitnet_runtime::maintenance::windows_setup;
use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Changes {
    pub service: bool,
    pub client: bool,
    pub legacy: bool,
}

impl Changes {
    pub fn record(slot: &mut bool, result: Result<(), AppError>) -> Result<(), AppError> {
        // A failed MSI can have side effects, even on a same-product repair.
        // A rejected execute sequence (1618) has not started this step at all.
        *slot = match &result {
            Ok(()) => true,
            Err(e) => !(windows_setup::is_msi_busy(e) || windows_setup::msi_not_started(e)),
        };
        result
    }
}

#[derive(Default)]
pub(super) struct Recovery {
    steps: Vec<(&'static str, Option<AppError>)>,
}

impl Recovery {
    pub fn record(&mut self, name: &'static str, result: Result<(), AppError>) {
        self.steps.push((name, result.err()));
    }

    pub fn complete(&self) -> bool {
        self.steps.iter().all(|(_, error)| error.is_none())
    }

    fn report(&self, error: &AppError, stage: &Path) -> serde_json::Value {
        let steps = self
            .steps
            .iter()
            .map(|(step, error)| {
                serde_json::json!({
                    "step":step, "ok":error.is_none(), "error":error
                })
            })
            .collect::<Vec<_>>();
        serde_json::json!({
            "time":bitnet_core::now_secs(),
            "version": bitnet_core::APP_VERSION,
            "failure":error, "recovered":self.complete(),
            "retained_directory":(!self.complete()).then(||stage.display().to_string()),
            "steps":steps,
        })
    }

    fn save(&self, error: &AppError, stage: &Path) -> Option<PathBuf> {
        let path = windows_setup::msi_log_directory().ok()?.join(format!(
            "recovery-{}-{}.json",
            bitnet_core::now_ms(),
            std::process::id()
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .ok()?;
        let bytes = serde_json::to_vec_pretty(&self.report(error, stage)).ok()?;
        file.write_all(&bytes).ok()?;
        file.sync_all().ok()?;
        Some(path)
    }

    pub fn finish(self, error: AppError, stage: &Path) -> AppError {
        let journal = self.save(&error, stage);
        self.summary(error, stage, journal.as_deref())
    }

    fn summary(&self, mut error: AppError, stage: &Path, journal: Option<&Path>) -> AppError {
        // Put the failing step and report location before a possibly long
        // verbose log path. The NSIS Unicode error channel has a fixed limit.
        let (summary, log) = error
            .message
            .split_once(" Log: ")
            .unwrap_or((&error.message, ""));
        let mut summary = summary.to_owned();
        if let Some((step, _)) = self.steps.iter().find(|(_, e)| e.is_some()) {
            summary = format!("Rollback incomplete ({step}). Recovery files retained. {summary}");
            error.code = ErrorCode::Unavailable;
            error.retryable = false;
        }
        if let Some(path) = journal {
            summary.push_str(&format!(" Report: {}", path.display()));
        } else {
            summary.push_str(" Recovery report unavailable.");
            if !self.complete() {
                summary.push_str(&format!(" Files: {}", stage.display()));
            }
        }
        if !log.is_empty() {
            summary.push_str(&format!(" Log: {log}"));
        }
        error.message = summary;
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn busy() -> AppError {
        AppError::new(
            ErrorCode::Busy,
            "MSI 1618 (Client.msi, install). Busy. Log: C:\\Temp\\test.log",
        )
    }
    #[test]
    fn contention_only_skips_the_rejected_msi() {
        let mut c = Changes::default();
        assert!(Changes::record(&mut c.service, Err(busy())).is_err());
        assert!(!c.service);
        Changes::record(&mut c.service, Ok(())).unwrap();
        assert!(Changes::record(&mut c.client, Err(busy())).is_err());
        assert!(c.service && !c.client);
        Changes::record(&mut c.client, Ok(())).unwrap();
        assert!(Changes::record(&mut c.legacy, Err(busy())).is_err());
        assert!(c.service && c.client && !c.legacy);
    }
    #[test]
    fn ordinary_failures_may_need_repair_but_a_failed_launch_does_not() {
        let mut touched = false;
        for (message, expected) in [
            ("MSI 1603 (Service.msi, install)", true),
            ("MSI not started (Service.msi, install)", false),
        ] {
            let result = Err(AppError::new(ErrorCode::Unavailable, message));
            assert!(Changes::record(&mut touched, result).is_err());
            assert_eq!(touched, expected);
        }
    }
    #[test]
    fn only_recovered_contention_can_be_retried_as_busy() {
        let mut recovery = Recovery::default();
        let stage = Path::new("stage");
        let path = Path::new("recovery.json");
        let recovered = recovery.summary(busy(), stage, Some(path));
        assert!(windows_setup::is_msi_busy(&recovered));
        assert!(recovered.retryable);
        assert!(recovered.message.contains("Report: recovery.json"));
        recovery.record(
            "service state",
            Err(AppError::new(ErrorCode::Unavailable, "stopped")),
        );
        let incomplete = recovery.summary(busy(), stage, None);
        assert!(!windows_setup::is_msi_busy(&incomplete));
        assert!(!incomplete.retryable);
        assert!(incomplete
            .message
            .contains("Rollback incomplete (service state)"));
        assert!(incomplete.message.contains("MSI 1618"));
        assert!(incomplete.message.contains("Files: stage"));
    }

    #[test]
    fn report_keeps_primary_failure_and_independent_recovery_steps() {
        let mut r = Recovery::default();
        r.record("user settings", Ok(()));
        let stage = Path::new("stage");
        assert!(r.report(&busy(), stage)["retained_directory"].is_null());
        r.record(
            "service MSI",
            Err(AppError::new(ErrorCode::Unavailable, "MSI 1603")),
        );
        r.record("service state", Ok(()));
        let report = r.report(&busy(), stage);
        assert_eq!(report["recovered"], false);
        assert_eq!(report["failure"]["message"], busy().message);
        assert_eq!(report["retained_directory"], "stage");
        assert_eq!(report["steps"][1]["error"]["message"], "MSI 1603");
        assert_eq!(report["steps"][2]["ok"], true);
    }
}
