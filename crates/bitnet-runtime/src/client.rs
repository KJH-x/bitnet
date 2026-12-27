use bitnet_core::*;
use std::{
    path::PathBuf,
    process::{Command as Process, Stdio},
    time::Duration,
};

const READ_GRACE: Duration = Duration::from_secs(1);

#[derive(Debug, Clone)]
pub struct Client {
    pub scope: Scope,
    exact_scope: bool,
    frontend: bool,
}
impl Client {
    pub fn new(scope: Scope) -> Self {
        Self {
            scope,
            exact_scope: false,
            frontend: false,
        }
    }
    pub fn exact(scope: Scope) -> Self {
        Self {
            scope,
            exact_scope: true,
            frontend: false,
        }
    }
    pub fn frontend(scope: Scope) -> Self {
        Self {
            frontend: true,
            ..Self::exact(scope)
        }
    }

    pub fn frontend_scope(service: &ServiceStatus) -> Scope {
        if service.running || (service.installed && service.detail.is_some()) {
            Scope::System
        } else {
            Scope::User
        }
    }

    /// A service in transition does not authorize switching a live client.
    pub fn observed_scope(current: Option<Scope>, service: &ServiceStatus) -> Scope {
        if service.installed && !service.running && service.detail.is_some() {
            current.unwrap_or(Scope::System)
        } else {
            Self::frontend_scope(service)
        }
    }

    pub async fn observe_service(current: Option<Scope>) -> ServiceStatus {
        confirm_service(current, || async {
            tokio::task::spawn_blocking(Self::service_status)
                .await
                .unwrap_or_else(|_| ServiceStatus {
                    installed: true,
                    detail: Some("Service query was interrupted".into()),
                    ..Default::default()
                })
        })
        .await
    }

    pub fn desktop_start_hidden() -> bool {
        let preferences = read_preferences();
        preferences.gui && preferences.start_hidden.unwrap_or(false)
    }

    pub async fn retire_legacy_personal_autostart() -> Result<(), AppError> {
        if simulation_only() {
            return Ok(());
        }
        let mut preferences = read_preferences();
        if !preferences.engine {
            return Ok(());
        }
        super::maintenance::execute(
            Scope::User,
            super::maintenance::MaintenanceAction::SetAutostart { enabled: false },
            false,
        )
        .await?;
        preferences.engine = false;
        write_preferences(&preferences)
    }
    pub fn service_status() -> ServiceStatus {
        if simulation_only() {
            ServiceStatus::default()
        } else {
            bitnet_platform::service::status()
        }
    }
    pub fn effective_scope(&self) -> Scope {
        if self.exact_scope || simulation_only() {
            return self.scope;
        }
        if self.scope == Scope::User && bitnet_platform::service::status().installed {
            Scope::System
        } else {
            self.scope
        }
    }
    pub async fn command(&self, command: Command) -> Result<ReplyData, AppError> {
        // A 128 KiB frame may end before PAGE records. Assemble a complete
        // page for every caller, including short dashboard and export reads.
        const PAGE: u32 = 40;
        let history = match command {
            Command::History { limit } => Some((limit, None)),
            Command::HistoryBefore { limit, before_id } => Some((limit, Some(before_id))),
            _ => None,
        };
        if let Some((limit, mut before)) = history {
            let client = Self::exact(self.effective_scope());
            let mut remaining = limit.clamp(1, 1000);
            let mut all = Vec::new();
            while remaining > 0 {
                let take = remaining.min(PAGE);
                let query = match before {
                    None => Command::History { limit: take },
                    Some(before_id) => Command::HistoryBefore {
                        limit: take,
                        before_id,
                    },
                };
                let reply = if self.frontend {
                    retry_read(|| client.command_once(query.clone())).await?
                } else {
                    client.command_once(query).await?
                };
                let ReplyData::History(rows) = reply else {
                    return Err(AppError::new(ErrorCode::Incompatible, "无效的历史记录响应"));
                };
                let Some(last) = rows.last().map(|row| row.id) else {
                    break;
                };
                if rows.len() > take as usize || before.is_some_and(|id| last >= id) {
                    return Err(AppError::new(ErrorCode::Incompatible, "历史记录分页异常"));
                }
                remaining -= rows.len() as u32;
                before = Some(last);
                all.extend(rows);
                if last <= 1 {
                    break;
                }
            }
            return Ok(ReplyData::History(all));
        }
        // HistorySince is already a long poll. Its subscriber resumes from the
        // last cursor. Keep mutations and long polls out of the retry path.
        if self.frontend && retryable_query(&command) {
            return retry_read(|| self.command_once(command.clone())).await;
        }
        self.command_once(command).await
    }

    async fn command_once(&self, mut command: Command) -> Result<ReplyData, AppError> {
        if simulation_only() {
            if self.scope != Scope::User || std::env::var_os("BITNET_DATA_DIR").is_none() {
                return Err(AppError::new(
                    ErrorCode::InvalidInput,
                    "模拟专用客户端必须使用独立用户数据目录",
                ));
            }
            let result = super::ipc::request(Scope::User, Command::Status).await?;
            let snapshot = result.snapshot()?;
            if !snapshot.capabilities.iter().any(|c| c == "simulation") {
                return Err(AppError::new(
                    ErrorCode::PermissionDenied,
                    "模拟专用客户端拒绝连接真实认证引擎",
                ));
            }
            if matches!(command, Command::Status) {
                return Ok(ReplyData::Snapshot(Box::new(snapshot)));
            }
            return super::ipc::request(Scope::User, command).await;
        }
        let effective = self.effective_scope();
        if effective == Scope::System
            && matches!(command, Command::Shutdown)
            && !crate::maintenance::system_service_supported()
        {
            return Err(AppError::new(
                ErrorCode::Unavailable,
                "BitNet Lite 无法停止系统后台",
            ));
        }
        let personal = self.frontend || (self.scope == Scope::User && effective == Scope::System);
        let mut requested_preferences = None;
        if personal {
            if let Command::SettingsPut { settings, .. } = &mut command {
                settings.validate()?;
                requested_preferences = Some(UserPreferences {
                    engine: settings.user_autostart,
                    gui: settings.gui_autostart,
                    start_hidden: self.frontend.then_some(settings.start_hidden),
                });
                // Shared service settings never represent a particular user's login items.
                let current = super::ipc::request(effective, Command::Status)
                    .await?
                    .snapshot()?;
                settings.user_autostart = current.settings.user_autostart;
                settings.gui_autostart = current.settings.gui_autostart;
                if self.frontend {
                    settings.start_hidden = current.settings.start_hidden;
                }
            }
        }
        let mut result = super::ipc::request(effective, command).await?;
        if let Some(mut preferences) = requested_preferences {
            let old = read_preferences();
            if self.frontend {
                preferences.engine = old.engine;
            } else {
                preferences.start_hidden = old.start_hidden;
            }
            if preferences.engine != old.engine {
                super::maintenance::execute(
                    Scope::User,
                    super::maintenance::MaintenanceAction::SetAutostart {
                        enabled: preferences.engine,
                    },
                    false,
                )
                .await
                .map_err(|_| {
                    AppError::new(
                        ErrorCode::Unavailable,
                        "共享设置已保存，但个人后台启动项更新失败；请刷新并修复启动项",
                    )
                })?;
            }
            if preferences.gui != old.gui {
                super::maintenance::execute(
                    Scope::User,
                    super::maintenance::MaintenanceAction::SetGuiAutostart {
                        enabled: preferences.gui,
                    },
                    false,
                )
                .await
                .map_err(|_| {
                    AppError::new(
                        ErrorCode::Unavailable,
                        "共享设置已保存，但个人 GUI 启动项更新失败；请刷新并修复启动项",
                    )
                })?;
            }
            write_preferences(&preferences)?;
        }
        if personal {
            if let ReplyData::Snapshot(snapshot) = &mut result {
                let preferences = read_preferences();
                snapshot.settings.user_autostart = !self.frontend && preferences.engine;
                snapshot.settings.gui_autostart = preferences.gui;
                if self.frontend {
                    if let Some(start_hidden) = preferences.start_hidden {
                        snapshot.settings.start_hidden = start_hidden;
                    }
                }
            }
        }
        Ok(result)
    }
    pub async fn status(&self) -> Result<Snapshot, AppError> {
        self.command(Command::Status).await?.snapshot()
    }

    /// Only the published snapshot determines whether the IPC peer is reachable.
    pub async fn poll_status(&self) -> Result<Snapshot, AppError> {
        retry_read(|| status_attempt(self.status())).await
    }

    pub async fn connect_frontend(&self, handoff: bool) -> Result<Snapshot, AppError> {
        let snapshot = match self.poll_status().await {
            Ok(snapshot) => snapshot,
            Err(error) if error.code == ErrorCode::Unavailable => {
                self.ensure_running().await?;
                self.poll_status().await?
            }
            Err(error) => return Err(error),
        };
        if handoff && self.frontend && snapshot.scope == Scope::System && !simulation_only() {
            let personal = Self::exact(Scope::User);
            if personal.status().await.is_ok() {
                personal.command(Command::Shutdown).await?;
            }
        }
        Ok(snapshot)
    }
    pub async fn ensure_running(&self) -> Result<(), AppError> {
        match status_attempt(self.status()).await {
            Ok(_) => return Ok(()),
            Err(error) if error.code == ErrorCode::Unavailable => {}
            Err(error) => return Err(error),
        }
        if simulation_only() {
            return Err(AppError::new(
                ErrorCode::Unavailable,
                "模拟引擎未就绪；不会启动真实认证引擎",
            ));
        }
        if super::maintenance::maintenance_in_progress() {
            return Err(AppError::new(
                ErrorCode::Busy,
                "安装维护正在交接认证控制权，请等待完成",
            ));
        }
        if self.effective_scope() == Scope::System {
            return Err(AppError::new(
                ErrorCode::Unavailable,
                "系统后台未就绪；不会启动第二个用户认证引擎，请检查或修复服务",
            ));
        }
        if self.exact_scope {
            let service = Self::service_status();
            if service.running
                || (service.detail.is_some() && (!self.frontend || service.installed))
            {
                return Err(AppError::new(
                    ErrorCode::Busy,
                    "请先停止系统后台，再启动个人引擎",
                ));
            }
        }
        let executable = engine_path()?;
        let mut process = Process::new(executable);
        process
            .arg("--user")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            process.creation_flags(0x08000000 | 0x00000008);
        }
        process
            .spawn()
            .map_err(|_| AppError::new(ErrorCode::Unavailable, "无法启动认证引擎；请修复安装"))?;
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if self.status().await.is_ok() {
                return Ok(());
            }
        }
        Err(AppError::new(
            ErrorCode::Unavailable,
            "认证引擎未能就绪；请查看诊断日志",
        ))
    }
}
fn simulation_only() -> bool {
    std::env::var("BITNET_SIMULATE_ONLY").as_deref() == Ok("1")
}
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct UserPreferences {
    engine: bool,
    gui: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start_hidden: Option<bool>,
}
fn read_preferences() -> UserPreferences {
    use std::io::Read;
    let Ok(paths) = bitnet_platform::paths(Scope::User) else {
        return UserPreferences::default();
    };
    if let Ok(file) = std::fs::File::open(paths.data_dir.join("preferences.json")) {
        let mut bytes = Vec::new();
        if file.take(4096).read_to_end(&mut bytes).is_ok() && bytes.len() < 4096 {
            if let Ok(mut value) = serde_json::from_slice::<UserPreferences>(&bytes) {
                if value.start_hidden.is_none() {
                    value.start_hidden = super::persistence::read_settings(&paths.config_file)
                        .ok()
                        .map(|settings| settings.start_hidden);
                }
                return value;
            }
        }
    }
    super::persistence::read_settings(&paths.config_file)
        .map(|s| UserPreferences {
            engine: s.user_autostart,
            gui: s.gui_autostart,
            start_hidden: Some(s.start_hidden),
        })
        .unwrap_or_default()
}
fn write_preferences(preferences: &UserPreferences) -> Result<(), AppError> {
    let path = bitnet_platform::paths(Scope::User)?
        .data_dir
        .join("preferences.json");
    let encoded = serde_json::to_vec(preferences)
        .map_err(|_| AppError::new(ErrorCode::Internal, "个人设置编码失败"))?;
    super::persistence::atomic_write(&path, &encoded)
}

#[cfg(windows)]
pub(crate) fn setup_gui_autostart(enabled: bool) -> Result<(), AppError> {
    let mut preferences = read_preferences();
    preferences.gui = enabled;
    write_preferences(&preferences)
}
pub fn engine_path() -> Result<PathBuf, AppError> {
    let current = std::env::current_exe()
        .map_err(|_| AppError::new(ErrorCode::Unavailable, "无法定位安装目录"))?;
    Ok(current.with_file_name(if cfg!(windows) {
        "bitengine.exe"
    } else {
        "bitengine"
    }))
}

async fn confirm_service<F: std::future::Future<Output = ServiceStatus>>(
    current: Option<Scope>,
    mut sample: impl FnMut() -> F,
) -> ServiceStatus {
    let first = sample().await;
    if current.is_some_and(|scope| Client::observed_scope(current, &first) != scope) {
        tokio::time::sleep(READ_GRACE).await;
        sample().await
    } else {
        first
    }
}

fn retryable_query(command: &Command) -> bool {
    matches!(
        command,
        Command::History { .. }
            | Command::HistoryBefore { .. }
            | Command::Statistics
            | Command::LogSize
    )
}

async fn status_attempt<T>(
    read: impl std::future::Future<Output = Result<T, AppError>>,
) -> Result<T, AppError> {
    tokio::time::timeout(Duration::from_secs(2), read)
        .await
        .map_err(|_| AppError::new(ErrorCode::Busy, "后台状态查询超时"))?
}

async fn retry_read<T, F: std::future::Future<Output = Result<T, AppError>>>(
    mut read: impl FnMut() -> F,
) -> Result<T, AppError> {
    match read().await {
        Err(err) if matches!(err.code, ErrorCode::Busy | ErrorCode::Unavailable) => {
            tokio::time::sleep(READ_GRACE).await;
            read().await
        }
        result => result,
    }
}

/// A slow observation must neither hold up Status nor enqueue another sample.
#[derive(Default, Clone)]
pub struct Ipv6Observer(std::sync::Arc<tokio::sync::Mutex<()>>);

impl Ipv6Observer {
    pub async fn observe(self, client: Client, check_external: bool) {
        if let Ok(_permit) = self.0.try_lock() {
            let _ = client
                .command(Command::ObserveIpv6 { check_external })
                .await;
        }
    }
}

#[cfg(test)]
mod polling_tests {
    use super::*;

    #[tokio::test]
    async fn service_restart_does_not_move_the_frontend_to_another_scope() {
        let mut polls = 0;
        let current = Some(Scope::System);
        let result = confirm_service(current, || {
            polls += 1;
            std::future::ready(ServiceStatus {
                installed: true,
                running: polls == 2,
                ..Default::default()
            })
        })
        .await;
        assert_eq!(polls, 2);
        assert_eq!(Client::observed_scope(current, &result), Scope::System);
        let pending = ServiceStatus {
            installed: true,
            detail: Some("pending".into()),
            ..Default::default()
        };
        for scope in [Scope::User, Scope::System] {
            assert_eq!(Client::observed_scope(Some(scope), &pending), scope);
        }
    }

    #[tokio::test]
    async fn transient_queries_wait_one_second_then_recover() {
        let start = tokio::time::Instant::now();
        let mut n = 0;
        let result = retry_read(|| {
            n += 1;
            std::future::ready(if n == 1 {
                Err(AppError::new(ErrorCode::Busy, "busy"))
            } else {
                Ok(42)
            })
        })
        .await;
        assert_eq!(result.unwrap(), 42);
        assert_eq!(n, 2);
        assert!(start.elapsed() >= Duration::from_secs(1));
    }

    #[tokio::test]
    async fn a_stalled_status_has_a_bounded_lifetime() {
        let error = status_attempt(std::future::pending::<Result<(), AppError>>())
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Busy);
    }

    #[tokio::test]
    async fn identity_errors_stop_immediately_and_outages_stop_after_one_retry() {
        for (code, count) in [
            (ErrorCode::PermissionDenied, 1),
            (ErrorCode::Incompatible, 1),
            (ErrorCode::Unavailable, 2),
        ] {
            let mut n = 0;
            let err = retry_read(|| {
                n += 1;
                std::future::ready(Err::<(), _>(AppError::new(code, "offline")))
            })
            .await
            .unwrap_err();
            assert_eq!(err.code, code);
            assert_eq!(n, count);
        }
    }

    #[test]
    fn retries_are_limited_to_snapshot_and_short_queries() {
        assert!(retryable_query(&Command::History { limit: 4 }));
        assert!(retryable_query(&Command::Statistics));
        for command in [
            Command::HistorySince { after_id: 1 },
            Command::Pause,
            Command::Shutdown,
            Command::Check,
            Command::ObserveIpv6 {
                check_external: false,
            },
        ] {
            assert!(!retryable_query(&command));
        }
    }
}
