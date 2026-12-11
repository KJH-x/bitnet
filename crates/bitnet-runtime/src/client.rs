use bitnet_core::*;
use std::{
    path::PathBuf,
    process::{Command as Process, Stdio},
    time::Duration,
};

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
    pub async fn command(&self, mut command: Command) -> Result<ReplyData, AppError> {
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

    pub async fn connect_frontend(&self, handoff: bool) -> Result<Snapshot, AppError> {
        let snapshot = match self.status().await {
            Ok(snapshot) => snapshot,
            Err(_) => {
                self.ensure_running().await?;
                self.status().await?
            }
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
        if self.status().await.is_ok() {
            return Ok(());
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
