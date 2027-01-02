use crate::{
    history::History,
    ipc::{Caller, Envelope},
    persistence,
};
use bitnet_core::*;
use bitnet_gateway::GatewayClient;
use bitnet_platform::{credentials::CredentialStore, service, AppPaths};
use fs2::FileExt;
use std::{
    fs::{File, OpenOptions},
    io::Write,
    net::Ipv4Addr,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch};

const SYSTEM_AUTHENTICATION_MESSAGE: &str = "BIT-mobile 由系统认证，无需校园门户登录或注销";
const VERIFICATION_STEP_TIMEOUT_SECS: u64 = 4;
const ENGINE_LOG_FILES: [&str; 5] = [
    "engine.jsonl",
    "engine.1.jsonl",
    "engine.2.jsonl",
    "engine.3.jsonl",
    "engine.4.jsonl",
];

mod traffic_switch;

enum Vault {
    Real(CredentialStore),
    Simulation,
}
#[derive(Clone, Copy)]
enum AccountActivation<'a> {
    Verify {
        allow_sign_out: bool,
    },
    Switch {
        confirmed: bool,
    },
    Traffic {
        from: &'a str,
        binding: &'a NetworkBinding,
    },
}
pub struct Engine {
    snapshot: Snapshot,
    paths: AppPaths,
    accounts: Vec<AccountSecret>,
    vault: Option<Vault>,
    gateway: GatewayClient,
    history: Option<History>,
    simulation: bool,
    next_check: u64,
    next_health: u64,
    last_health_finished: Option<Instant>,
    last_gateway_status_at: Option<u64>,
    health_job: Option<HealthJob>,
    ipv6_observe_until: Option<Instant>,
    ipv6_local_sampled_at: Option<Instant>,
    failed_credential: Option<String>,
    temporary_login: Option<(String, String)>,
    publish: watch::Sender<Snapshot>,
    simulation_session: GatewaySession,
    stopping: bool,
    domain_lock: Option<crate::controller::DomainLock>,
    domain_key: Option<String>,
    recovery_started: Option<std::time::Instant>,
    stable_checks: u32,
    online_window: Option<(std::time::Instant, std::time::Instant)>,
    network_changes: Option<watch::Receiver<u64>>,
}

impl Engine {
    pub fn open(
        scope: Scope,
        simulation: bool,
        publish: watch::Sender<Snapshot>,
    ) -> Result<Self, AppError> {
        let paths = bitnet_platform::paths(scope)?;
        Self::open_in(scope, simulation, publish, paths)
    }
    fn open_in(
        scope: Scope,
        simulation: bool,
        publish: watch::Sender<Snapshot>,
        paths: AppPaths,
    ) -> Result<Self, AppError> {
        std::fs::create_dir_all(&paths.data_dir)
            .map_err(|_| AppError::new(ErrorCode::PermissionDenied, "无法创建状态目录"))?;
        let settings = persistence::read_settings(&paths.config_file)?;
        let gateway =
            GatewayClient::new(settings.gateway.clone()).map_err(|e| e.into_app_error())?;
        let mut snapshot = Snapshot::new(scope);
        snapshot.settings = settings;
        if !simulation {
            snapshot.service = crate::system_probe::blocking_status();
        }
        snapshot.capabilities.push("enable_automatic".into());
        snapshot.capabilities.push("verify_account".into());
        snapshot.capabilities.push("switch_account".into());
        snapshot
            .capabilities
            .push("logout_and_delete_account".into());
        snapshot.capabilities.push("traffic_switch".into());
        snapshot.capabilities.push("login_once".into());
        snapshot.capabilities.push("network_permissions".into());
        snapshot.capabilities.push("clear_logs".into());
        snapshot.capabilities.push("probe_ipv6".into());
        snapshot.capabilities.push("observe_ipv6".into());
        let (vault, accounts) = if simulation {
            snapshot.capabilities.push("simulation".into());
            (
                Some(Vault::Simulation),
                vec![AccountSecret {
                    id: "demo".into(),
                    username: "demo".into(),
                    password: Secret::new("simulation-only"),
                }],
            )
        } else {
            match CredentialStore::open(scope, &paths.data_dir)
                .and_then(|store| Ok((store.load()?, store)))
            {
                Ok((accounts, store)) => (Some(Vault::Real(store)), accounts),
                Err(e) => {
                    snapshot.last_error = Some(e);
                    snapshot.state = EngineState::CredentialsUnavailable;
                    (None, Vec::new())
                }
            }
        };
        snapshot.capabilities.push("history_since".into());
        let history = History::open(&paths.history_file).ok();
        if let Some(h) = &history {
            let _ = h.prune(snapshot.settings.history_retention_days);
            snapshot.history_cursor = h
                .recent(1)
                .ok()
                .and_then(|v| v.first().map(|e| e.id))
                .unwrap_or_default();
            snapshot.last_success_at = h.statistics().ok().and_then(|s| s.last_success_at);
        }
        let mut result = Self {
            snapshot,
            paths,
            accounts,
            vault,
            gateway,
            history,
            simulation,
            next_check: 0,
            next_health: 0,
            last_health_finished: None,
            last_gateway_status_at: None,
            health_job: None,
            ipv6_observe_until: None,
            ipv6_local_sampled_at: None,
            failed_credential: None,
            temporary_login: None,
            publish,
            simulation_session: GatewaySession {
                auth: AuthState::Unauthenticated,
                ip: Some(Ipv4Addr::new(127, 0, 0, 1)),
                ..Default::default()
            },
            stopping: false,
            domain_lock: None,
            domain_key: None,
            recovery_started: None,
            stable_checks: 0,
            online_window: None,
            network_changes: None,
        };
        result.account_metadata();
        result.snapshot.history_available = Some(result.history.is_some());
        prune_logs(
            &result.paths.log_dir,
            result.snapshot.settings.log_retention_days,
        );
        result.event(
            "engine_start",
            if simulation {
                "模拟认证引擎启动，不访问校园网"
            } else {
                "认证引擎启动"
            },
            None,
            None,
        );
        result.emit();
        Ok(result)
    }
    fn account_metadata(&mut self) {
        self.snapshot.credential_store_available = Some(self.vault.is_some());
        self.snapshot.accounts = self
            .accounts
            .iter()
            .map(|a| AccountInfo {
                id: a.id.clone(),
                username: a.username.clone(),
                has_password: !a.password.is_empty(),
            })
            .collect();
    }
    fn emit(&mut self) {
        self.snapshot.credential_store_available = Some(self.vault.is_some());
        self.snapshot.history_available = Some(self.history.is_some());
        self.snapshot.sequence = self.snapshot.sequence.wrapping_add(1);
        self.snapshot.history_cursor = self
            .publish
            .borrow()
            .history_cursor
            .max(self.snapshot.history_cursor);
        self.publish.send_replace(self.snapshot.clone());
    }
    fn event(&self, kind: &str, message: &str, account: Option<&str>, duration: Option<u64>) {
        let level = match kind {
            "error" | "login_failure" => "error",
            "session_lost" => "warning",
            _ => "info",
        };
        let details = self.event_context(level);
        self.write_event(level, kind, message, account, duration, &details);
    }

    fn event_context(&self, level: &str) -> serde_json::Value {
        serde_json::json!({
            "schema_version": 2, "level": level, "app_version": APP_VERSION,
            "scope": self.snapshot.scope, "engine_pid": std::process::id(),
            "credential_store_available": self.vault.is_some(),
            "history_available": self.history.is_some(),
            "state": self.snapshot.state, "environment": self.snapshot.environment,
            "auth_state": self.snapshot.session.auth,
            "last_gateway_status_at": self.last_gateway_status_at,
            "network": network_fingerprint(&self.snapshot), "generation": self.snapshot.network_generation,
            "interface_index": self.snapshot.active_binding.as_ref().map(|b| b.interface_index),
            "retry_count": self.snapshot.retry_count, "next_retry_at": self.snapshot.next_retry_at,
            "error_code": self.snapshot.last_error.as_ref().map(|e| e.code)
        })
    }

    fn write_event(
        &self,
        level: &str,
        kind: &str,
        message: &str,
        account: Option<&str>,
        duration: Option<u64>,
        details: &serde_json::Value,
    ) {
        if let Some(history) = &self.history {
            if history
                .record_details(kind, message, account, duration, details)
                .is_ok()
            {
                let cursor = history.last_insert_id();
                self.publish
                    .send_modify(|state| state.history_cursor = cursor);
            }
        }
        if log_rank(level) > log_rank(&self.snapshot.settings.log_level) {
            return;
        }
        let value = serde_json::json!({"at":now_secs(),"level":level,"kind":kind,"message":message,"details":details});
        if !self.simulation && self.snapshot.scope == Scope::System {
            crate::os_log::write(level, message);
        }
        let _ = append_engine_log(&self.paths.log_dir, &value);
    }
    fn close_online_window(&mut self) {
        if let Some((started, confirmed)) = self.online_window.take() {
            // A late loss notification or shutdown may close this segment
            // well after the last confirmed observation. Keep event order.
            let mut details = self.event_context("info");
            let end_ms = now_ms().saturating_sub(confirmed.elapsed().as_millis());
            details["confirmed_at_ms"] = serde_json::json!(end_ms as u64);
            self.write_event(
                "info",
                "online_segment",
                "已记录一段在线时间",
                None,
                Some(confirmed.duration_since(started).as_millis() as u64),
                &details,
            );
        }
    }
    fn observe_online(&mut self) {
        if self.snapshot.health.checked_at.is_none() {
            self.next_health = 0;
        }
        let now = std::time::Instant::now();
        if self.online_window.is_some_and(|(_, last)| {
            now.duration_since(last).as_secs()
                > self
                    .snapshot
                    .settings
                    .status_interval_secs
                    .saturating_mul(2)
        }) {
            self.close_online_window();
        }
        match &mut self.online_window {
            Some((_, last)) => *last = now,
            None => self.online_window = Some((now, now)),
        }
    }
    fn persist(&mut self) -> Result<(), AppError> {
        self.snapshot.settings.revision = self.snapshot.settings.revision.saturating_add(1);
        persistence::write_settings(&self.paths.config_file, &self.snapshot.settings)
    }
    fn save_accounts(&mut self, accounts: &[AccountSecret]) -> Result<(), AppError> {
        match &self.vault {
            Some(Vault::Real(store)) => store.save(accounts),
            Some(Vault::Simulation) => Ok(()),
            None => {
                let store = CredentialStore::open(self.snapshot.scope, &self.paths.data_dir)?;
                if !store.load()?.is_empty() {
                    return Err(AppError::new(
                        ErrorCode::CredentialsUnavailable,
                        "请重启后台以重新读取已保存的账号，再修改账号",
                    ));
                }
                store.save(accounts)?;
                self.vault = Some(Vault::Real(store));
                Ok(())
            }
        }
    }
    fn set_error(&mut self, error: AppError) {
        self.snapshot.last_error = Some(error.clone());
        if matches!(
            error.code,
            ErrorCode::Credentials | ErrorCode::CredentialsUnavailable
        ) {
            self.snapshot.state = if error.code == ErrorCode::Credentials {
                EngineState::AuthError
            } else {
                EngineState::CredentialsUnavailable
            };
            self.snapshot.next_retry_at = None;
        } else {
            self.snapshot.retry_count = self.snapshot.retry_count.saturating_add(1);
            let delay = retry_delay(
                self.snapshot.retry_count,
                self.snapshot.settings.retry_max_secs,
                now_secs() % 21,
            );
            self.snapshot.next_retry_at = Some(now_secs() + delay);
            self.next_check = now_secs() + delay;
            self.snapshot.state = EngineState::Retrying;
        }
        self.event("error", &error.message, None, None);
    }
    fn selected(
        &self,
        binding: Option<&NetworkBinding>,
        explicit: Option<&str>,
    ) -> Result<Option<&AccountSecret>, AppError> {
        let selected = if let Some(id) = explicit {
            Some(id.to_string())
        } else {
            let interface = binding.and_then(|b| {
                self.snapshot
                    .interfaces
                    .iter()
                    .find(|i| i.id == b.interface_id)
            });
            resolve_account(&self.snapshot.settings, interface)?
        };
        Ok(selected.and_then(|id| self.accounts.iter().find(|a| a.id == id)))
    }
    async fn gateway_status(&self) -> Result<GatewaySession, AppError> {
        if self.simulation {
            Ok(self.simulation_session.clone())
        } else {
            let mut config = self.snapshot.settings.gateway.clone();
            config.timeout_secs = self.snapshot.settings.request_timeout_secs;
            GatewayClient::new(config)
                .map_err(|e| e.into_app_error())?
                .status(self.snapshot.active_binding.as_ref())
                .await
                .map_err(|e| e.into_app_error())
        }
    }
    async fn refresh_network(&mut self) -> Result<(), AppError> {
        let interfaces = if self.simulation {
            vec![NetworkInterface {
                id: "simulation".into(),
                name: "本地模拟网络 / Simulation".into(),
                index: 1,
                ipv4: vec![Ipv4Addr::LOCALHOST],
                gateway: Some(Ipv4Addr::LOCALHOST),
                up: true,
                wireless: false,
                ssid: None,
                virtual_adapter: false,
                alternate_adapter: false,
                dns: Vec::new(),
                dns_config: None,
                ipv6: Vec::new(),
                ipv6_details: Vec::new(),
                ipv4_mode: None,
                ipv6_enabled: None,
                ipv6_config: Default::default(),
                ipv6_maintenance: Default::default(),
            }]
        } else {
            bitnet_platform::network::interfaces_with_policy(false).await?
        };
        let binding = if self.simulation {
            Some(NetworkBinding {
                interface_id: "simulation".into(),
                interface_index: 1,
                source_ip: Ipv4Addr::LOCALHOST,
            })
        } else if let Some(id) = &self.snapshot.settings.interface_id {
            interfaces
                .iter()
                .find(|i| &i.id == id)
                .filter(|i| {
                    self.snapshot
                        .settings
                        .interface_ssid
                        .as_ref()
                        .is_none_or(|ssid| i.ssid.as_ref() == Some(ssid))
                })
                .and_then(|i| i.binding())
        } else {
            let ip = url::Url::parse(&self.snapshot.settings.gateway.base_url)
                .ok()
                .and_then(|u| u.host_str()?.parse::<Ipv4Addr>().ok())
                .ok_or_else(|| {
                    AppError::new(ErrorCode::InvalidInput, "认证网关必须为明确的 IPv4 地址")
                })?;
            bitnet_platform::network::preferred_binding(ip)?
        };
        let previous_interfaces = &self.snapshot.interfaces;
        let network_changed = self.snapshot.active_binding != binding
            || previous_interfaces.len() != interfaces.len()
            || previous_interfaces
                .iter()
                .zip(&interfaces)
                .any(|(old, current)| {
                    old.id != current.id
                        || old.name != current.name
                        || old.index != current.index
                        || old.ipv4 != current.ipv4
                        || old.gateway != current.gateway
                        || old.up != current.up
                        || old.wireless != current.wireless
                        || old.ssid != current.ssid
                        || old.virtual_adapter != current.virtual_adapter
                        || old.alternate_adapter != current.alternate_adapter
                });
        let network_change = network_changed.then(|| {
            let mut changes = Vec::new();
            for old in previous_interfaces {
                match interfaces.iter().find(|current| current.id == old.id) {
                    None => changes.push(serde_json::json!({"interface_index": old.index, "change": "removed"})),
                    Some(current) => {
                        let mut fields = Vec::new();
                        if old.index != current.index { fields.push("interface_index"); }
                        if old.name != current.name { fields.push("name"); }
                        if old.ipv4 != current.ipv4 { fields.push("ipv4_addresses"); }
                        if old.gateway != current.gateway { fields.push("gateway"); }
                        if old.up != current.up { fields.push("link"); }
                        if old.wireless != current.wireless { fields.push("wireless"); }
                        if old.ssid != current.ssid { fields.push("ssid"); }
                        if old.virtual_adapter != current.virtual_adapter { fields.push("virtual_adapter"); }
                        if old.alternate_adapter != current.alternate_adapter { fields.push("alternate_adapter"); }
                        if !fields.is_empty() {
                            changes.push(serde_json::json!({
                                "interface_index": current.index, "previous_index": old.index,
                                "change": "updated", "fields": fields,
                                "link_up_before": old.up, "link_up_after": current.up,
                                "ipv4_count_before": old.ipv4.len(), "ipv4_count_after": current.ipv4.len()
                            }));
                        }
                    }
                }
            }
            for current in &interfaces {
                if !previous_interfaces.iter().any(|old| old.id == current.id) {
                    changes.push(serde_json::json!({
                        "interface_index": current.index, "change": "added",
                        "link_up": current.up, "ipv4_count": current.ipv4.len()
                    }));
                }
            }
            serde_json::json!({
                "binding_changed": self.snapshot.active_binding != binding,
                "previous_interface_index": self.snapshot.active_binding.as_ref().map(|b| b.interface_index),
                "interface_index": binding.as_ref().map(|b| b.interface_index),
                "previous_auth_state": self.snapshot.session.auth,
                "interface_order_changed": previous_interfaces.iter().map(|i| &i.id).ne(interfaces.iter().map(|i| &i.id)),
                "interfaces": changes
            })
        });
        let interface = binding.as_ref().and_then(|binding| {
            interfaces.iter().find(|candidate| {
                candidate.id == binding.interface_id && candidate.index == binding.interface_index
            })
        });
        let previous_interface = active_interface(&self.snapshot);
        let ipv6_changed = previous_interfaces
            .iter()
            .zip(&interfaces)
            .any(|(old, current)| {
                old.ipv6 != current.ipv6 || old.ipv6_enabled != current.ipv6_enabled
            });
        let dns_changed = interface.map(|i| (&i.dns, &i.dns_config))
            != previous_interface.map(|i| (&i.dns, &i.dns_config));
        if network_changed {
            self.close_online_window();
            if self.snapshot.session.auth == AuthState::Authenticated
                && self.recovery_started.is_none()
            {
                self.recovery_started = Some(std::time::Instant::now());
            }
            self.stable_checks = 0;
            self.snapshot.network_generation = self.snapshot.network_generation.wrapping_add(1);
            self.snapshot.retry_count = 0;
            self.snapshot.next_retry_at = None;
            self.snapshot.session = GatewaySession::default();
            self.last_gateway_status_at = None;
            self.snapshot.health = HealthStatus::default();
        } else if ipv6_changed {
            self.snapshot.health.ipv6_probes.clear();
            self.snapshot.health.ipv6_checked_at = None;
            // Invalidate proof from the old address set without discarding the
            // result of the Internet probes themselves.
            for probe in &mut self.snapshot.health.health_probes {
                probe.used_ipv6 = None;
                probe.on_selected_interface = None;
            }
        }
        if network_changed || ipv6_changed || dns_changed {
            self.next_health = 0;
        }
        if !self.simulation {
            crate::health_probe::update_ipv6_status(
                &mut self.snapshot.health,
                interface,
                &interfaces,
                &self.snapshot.settings.language,
            );
        }
        self.snapshot.connection_ipv6 = connection_ipv6(interface);
        self.snapshot.interfaces = interfaces;
        self.snapshot.active_binding = binding;
        if let Some(change) = network_change {
            let mut details = self.event_context("info");
            details["network_change"] = change;
            self.write_event(
                "info",
                "network_change",
                "网络接口或出口发生变化，重新评估认证环境",
                None,
                None,
                &details,
            );
        }
        let system_authentication = uses_system_authentication(&self.snapshot);
        if !self.simulation {
            let key = self.snapshot.active_binding.as_ref().and_then(|binding| {
                (!system_authentication).then(|| {
                    crate::controller::domain_key(&self.snapshot.settings.gateway.base_url, binding)
                })
            });
            if self.domain_key != key {
                // Acquire before publishing a usable binding. A contending
                // engine remains available over IPC for diagnosis and repair.
                let reservation = key
                    .as_ref()
                    .map(|key| crate::controller::DomainLock::acquire(key))
                    .transpose()?;
                self.domain_lock = reservation;
                self.domain_key = key;
            }
        }
        self.snapshot.network_trusted = !system_authentication
            && !network_permission_denied(&self.snapshot)
            && (self.simulation
                || network_fingerprint(&self.snapshot)
                    .is_some_and(|key| self.snapshot.settings.trusted_networks.contains(&key)));
        if self.snapshot.active_binding.is_none() {
            self.snapshot.environment = if self
                .snapshot
                .interfaces
                .iter()
                .any(|i| i.up && !i.ipv4.is_empty())
            {
                Environment::Unknown
            } else {
                Environment::NoNetwork
            };
            self.snapshot.state = EngineState::Idle;
        }
        Ok(())
    }
    pub async fn check(&mut self, allow_login: bool) -> Result<(), AppError> {
        // An interactive check can be cancelled by its caller. Let the daemon
        // own a fresh check and the complete logout / restore transaction.
        if self.check_network(allow_login, false).await?
            && self.traffic_pair(&self.snapshot.session).is_some()
        {
            self.next_check = 0;
        }
        Ok(())
    }
    async fn check_network(
        &mut self,
        allow_login: bool,
        explicit_login: bool,
    ) -> Result<bool, AppError> {
        if !self.simulation {
            self.snapshot.service = crate::system_probe::service_status().await;
        }
        self.next_check = now_secs() + self.snapshot.settings.status_interval_secs;
        self.refresh_network().await?;
        if self.snapshot.active_binding.is_none() {
            self.emit();
            return Ok(false);
        }
        let system_authentication = uses_system_authentication(&self.snapshot);
        if system_authentication
            || (!explicit_login
                && ignored_network(&self.snapshot.settings, active_interface(&self.snapshot)))
        {
            self.close_online_window();
            self.recovery_started = None;
            self.stable_checks = 0;
            self.snapshot.retry_count = 0;
            self.snapshot.next_retry_at = None;
            self.snapshot.session = GatewaySession::default();
            let old_health = std::mem::take(&mut self.snapshot.health);
            self.snapshot.health = HealthStatus {
                ipv6: old_health.ipv6,
                ipv6_status: old_health.ipv6_status,
                ipv6_detail: old_health.ipv6_detail,
                ipv6_checked_at: old_health.ipv6_checked_at,
                ipv6_probes: old_health.ipv6_probes,
                local_ipv6: old_health.local_ipv6,
                public_ipv6: old_health.public_ipv6,
                ..HealthStatus::default()
            };
            self.snapshot.environment = Environment::NonCampus;
            self.snapshot.state = EngineState::Idle;
            if system_authentication {
                self.snapshot.last_error = None;
            }
            self.emit();
            return Ok(false);
        }
        self.snapshot.state = EngineState::Checking;
        self.emit();
        let session = read_until_stop(self.gateway_status(), service::stopped())
            .await?
            .map_err(|mut error| {
                error.message = format!("网关认证状态查询: {}", error.message);
                error
            })?;
        self.last_gateway_status_at = Some(now_secs());
        // A private default gateway is normal on campus too. Only report an
        // upstream router when the gateway actually observes a different IP.
        let routed = session
            .ip
            .zip(self.snapshot.active_binding.as_ref())
            .is_some_and(|(observed, binding)| {
                binding.source_ip.is_private() && observed != binding.source_ip
            });
        let previous_environment = self.snapshot.environment.clone();
        let previous_auth = self.snapshot.session.auth.clone();
        self.snapshot.environment = if !self.snapshot.network_trusted {
            Environment::Unknown
        } else if routed {
            Environment::RoutedCampus
        } else {
            Environment::Campus
        };
        if self.snapshot.session.auth == AuthState::Authenticated
            && session.auth == AuthState::Unauthenticated
            && self.recovery_started.is_none()
        {
            self.recovery_started = Some(std::time::Instant::now());
            let mut details = self.event_context("warning");
            details["previous_auth_state"] = serde_json::json!(self.snapshot.session.auth);
            details["observed_auth_state"] = serde_json::json!(session.auth);
            self.write_event(
                "warning",
                "session_lost",
                "认证会话已失效，等待恢复条件",
                None,
                None,
                &details,
            );
        }
        if session.auth != AuthState::Authenticated {
            self.close_online_window();
        }
        self.snapshot.session = session;
        if previous_environment != self.snapshot.environment
            || previous_auth != self.snapshot.session.auth
        {
            let mut details = self.event_context("info");
            details["previous_environment"] = serde_json::json!(previous_environment);
            details["previous_auth_state"] = serde_json::json!(previous_auth);
            self.write_event(
                "info",
                "environment_observed",
                "已检查当前网络和认证状态",
                None,
                None,
                &details,
            );
        }
        let online = self.snapshot.session.auth == AuthState::Authenticated;
        if self.snapshot.session.auth == AuthState::Unauthenticated
            || (online
                && self
                    .temporary_login
                    .as_ref()
                    .is_some_and(|(network, user)| {
                        network_fingerprint(&self.snapshot).as_ref() != Some(network)
                            || self
                                .snapshot
                                .session
                                .username
                                .as_ref()
                                .is_some_and(|current| current != user)
                    }))
        {
            self.temporary_login = None;
        }
        self.reconcile_auth(allow_login).await?;
        // Only act on a fresh authenticated gateway sample, never cached
        // history, a health probe, or the side effects of signing in.
        Ok(online && allow_login)
    }

    async fn periodic_check(
        &mut self,
        event: Option<&mut watch::Receiver<u64>>,
    ) -> Result<(), AppError> {
        let sampled = if let Some(event) = event {
            tokio::select! {
                biased;
                _ = event.changed() => {
                    self.next_check = now_secs() + 2;
                    return Ok(());
                }
                result = self.check_network(true, false) => result?,
            }
        } else {
            self.check_network(true, false).await?
        };
        // Once a switch starts, its own network watcher handles recovery.
        // Dropping the future here could leave verification_hold set.
        if sampled && !service::is_stopping() {
            self.check_traffic_switch().await;
        }
        Ok(())
    }

    async fn enable_automatic(&mut self, expected_network: &str) -> Result<(), AppError> {
        self.check(false).await?;
        if uses_system_authentication(&self.snapshot) {
            return Err(AppError::new(
                ErrorCode::InvalidInput,
                SYSTEM_AUTHENTICATION_MESSAGE,
            ));
        }
        if self.snapshot.environment == Environment::NonCampus {
            return Err(AppError::new(
                ErrorCode::InvalidInput,
                "当前网络被网络规则忽略，无法启用自动认证",
            ));
        }
        if self.snapshot.session.auth == AuthState::Unknown {
            return Err(AppError::new(
                ErrorCode::GatewayUnavailable,
                "未能确认当前网关的认证状态，请检查连接后重试",
            ));
        }
        if self
            .selected(self.snapshot.active_binding.as_ref(), None)?
            .is_none_or(|account| account.password.is_empty())
        {
            return Err(AppError::new(
                ErrorCode::Credentials,
                "请先保存并选择校园账号",
            ));
        }
        // The read-only gateway probe above awaited network I/O. Check again
        // before storing the user's approval for the displayed network.
        let network_generation = self.snapshot.network_generation;
        self.refresh_network().await?;
        let key = network_fingerprint(&self.snapshot).filter(|key| {
            self.snapshot.network_generation == network_generation && key == expected_network
        });
        let Some(key) = key else {
            self.next_check = 0;
            return Err(AppError::new(
                ErrorCode::ConfirmationRequired,
                "当前网络已变化，请检查网卡并重新确认",
            ));
        };
        let mut settings = self.snapshot.settings.clone();
        remember_network(&self.snapshot, &mut settings, key, true)?;
        settings.automatic = true;
        if settings != self.snapshot.settings {
            settings.revision = settings.revision.saturating_add(1);
            persistence::write_settings(&self.paths.config_file, &settings)?;
            self.snapshot.settings = settings;
            self.event("network_trust", "已允许在当前网络自动认证", None, None);
        }
        self.snapshot.network_trusted = true;
        if self
            .snapshot
            .last_error
            .as_ref()
            .is_some_and(|error| error.code == ErrorCode::ConfirmationRequired)
        {
            self.snapshot.last_error = None;
        }
        self.next_check = 0;
        Ok(())
    }
    async fn reconcile_auth(&mut self, allow_login: bool) -> Result<(), AppError> {
        if self.snapshot.session.auth == AuthState::Authenticated {
            self.observe_online();
            if let Some(recovery) = self.recovery_started.take() {
                self.event(
                    "reconnect",
                    "已复核认证会话恢复",
                    None,
                    Some(recovery.elapsed().as_millis() as u64),
                );
            }
            self.stable_checks = self.stable_checks.saturating_add(1);
            self.next_check = now_secs()
                + stable_check_delay(
                    self.stable_checks,
                    self.snapshot.settings.status_interval_secs,
                );
            self.snapshot.state = if self.snapshot.health.internet == Health::Degraded {
                EngineState::NetworkDegraded
            } else {
                EngineState::Online
            };
            self.snapshot.retry_count = 0;
            self.snapshot.next_retry_at = None;
            self.snapshot.last_error = None;
        } else if self.snapshot.settings.paused || self.snapshot.verification_hold {
            self.close_online_window();
            self.stable_checks = 0;
            self.snapshot.state = EngineState::Paused;
        } else if self.snapshot.session.auth == AuthState::Unknown {
            self.snapshot.state = EngineState::Idle;
        } else if self.accounts.is_empty() {
            self.snapshot.state = if self.vault.is_none() {
                EngineState::CredentialsUnavailable
            } else {
                EngineState::NeedsCredentials
            };
        } else if allow_login && self.snapshot.settings.automatic && !self.snapshot.network_trusted
        {
            self.snapshot.state = EngineState::Idle;
            self.snapshot.last_error = (!network_permission_denied(&self.snapshot)).then(|| {
                AppError::new(
                    ErrorCode::ConfirmationRequired,
                    "此网络尚未确认；请先信任当前网络再启用自动登录",
                )
            });
        } else if allow_login && self.snapshot.settings.automatic {
            let selected = self
                .selected(self.snapshot.active_binding.as_ref(), None)?
                .map(|a| a.id.clone());
            if selected.as_ref().is_some_and(|id| {
                self.failed_credential.as_ref() == Some(id)
                    || self.snapshot.settings.blocked_accounts.contains(id)
            }) {
                self.snapshot.state = EngineState::AuthError;
            } else if selected.is_some() {
                if service::is_stopping() {
                    return Ok(());
                }
                self.login_selected(selected.as_deref()).await?;
            } else {
                self.snapshot.state = EngineState::NeedsCredentials;
            }
        } else {
            self.snapshot.state = EngineState::Idle;
        }
        self.emit();
        Ok(())
    }
    async fn login_selected(&mut self, id: Option<&str>) -> Result<(), AppError> {
        let account = self
            .selected(self.snapshot.active_binding.as_ref(), id)?
            .cloned()
            .ok_or_else(|| AppError::new(ErrorCode::Credentials, "请先添加并选择校园账号"))?;
        self.snapshot.state = EngineState::LoggingIn;
        self.emit();
        let start = std::time::Instant::now();
        let result = if self.simulation {
            self.simulate_login(&account)
        } else {
            self.gateway
                .login(
                    &account.username,
                    account.password.expose(),
                    self.snapshot.active_binding.as_ref(),
                )
                .await
                .map_err(|e| e.into_app_error())
        };
        match result {
            Ok(session) => {
                self.temporary_login = None;
                self.snapshot.session = session;
                self.observe_online();
                self.snapshot.state = EngineState::Online;
                self.snapshot.last_error = None;
                self.snapshot.last_success_at = Some(now_secs());
                self.snapshot.retry_count = 0;
                self.snapshot.next_retry_at = None;
                self.failed_credential = None;
                if self
                    .snapshot
                    .settings
                    .blocked_accounts
                    .contains(&account.id)
                {
                    self.snapshot
                        .settings
                        .blocked_accounts
                        .retain(|id| id != &account.id);
                    self.persist()?;
                }
                self.event(
                    "login_success",
                    "登录成功并已复核",
                    Some(&account.id),
                    Some(start.elapsed().as_millis() as u64),
                );
                if let Some(recovery) = self.recovery_started.take() {
                    self.event(
                        "reconnect",
                        "认证会话已恢复",
                        Some(&account.id),
                        Some(recovery.elapsed().as_millis() as u64),
                    );
                }
                Ok(())
            }
            Err(e) => {
                if e.code == ErrorCode::Credentials {
                    self.failed_credential = Some(account.id.clone());
                    if !self
                        .snapshot
                        .settings
                        .blocked_accounts
                        .contains(&account.id)
                    {
                        self.snapshot
                            .settings
                            .blocked_accounts
                            .push(account.id.clone());
                        self.persist()?;
                    }
                }
                self.event(
                    "login_failure",
                    &e.message,
                    Some(&account.id),
                    Some(start.elapsed().as_millis() as u64),
                );
                Err(e)
            }
        }
    }
    fn simulate_login(&mut self, account: &AccountSecret) -> Result<GatewaySession, AppError> {
        if account.password.expose() == "wrong" {
            return Err(AppError::new(ErrorCode::Credentials, "模拟密码错误"));
        }
        self.simulation_session = GatewaySession {
            auth: AuthState::Authenticated,
            username: Some(account.username.clone()),
            ip: Some(Ipv4Addr::LOCALHOST),
            bytes_used: Some(1024),
            online_seconds: Some(0),
            balance: Some(20.0),
        };
        Ok(self.simulation_session.clone())
    }

    async fn verification_binding(
        &mut self,
        expected_network: &str,
        expected_binding: Option<&NetworkBinding>,
    ) -> Result<NetworkBinding, AppError> {
        self.refresh_network().await?;
        if uses_system_authentication(&self.snapshot) {
            return Err(AppError::new(
                ErrorCode::InvalidInput,
                SYSTEM_AUTHENTICATION_MESSAGE,
            ));
        }
        if ignored_network(&self.snapshot.settings, active_interface(&self.snapshot)) {
            return Err(AppError::new(
                ErrorCode::InvalidInput,
                "当前网络已设置为忽略，无法进行此项认证",
            ));
        }
        if network_fingerprint(&self.snapshot).as_deref() != Some(expected_network) {
            return Err(verification_network_changed());
        }
        if expected_binding
            .is_some_and(|expected| self.snapshot.active_binding.as_ref() != Some(expected))
        {
            return Err(verification_network_changed());
        }
        self.snapshot
            .active_binding
            .clone()
            .ok_or_else(verification_network_changed)
    }

    fn verification_gateway(&self) -> Result<GatewayClient, AppError> {
        let mut config = self.snapshot.settings.gateway.clone();
        config.timeout_secs = self
            .snapshot
            .settings
            .request_timeout_secs
            .min(VERIFICATION_STEP_TIMEOUT_SECS);
        GatewayClient::new(config).map_err(|error| error.into_app_error())
    }

    fn verification_changes(&self) -> Option<watch::Receiver<u64>> {
        let mut changes = self.network_changes.clone().filter(|_| !self.simulation);
        if let Some(changes) = &mut changes {
            changes.borrow_and_update();
        }
        changes
    }

    async fn verification_status(
        &self,
        gateway: &GatewayClient,
        binding: &NetworkBinding,
        changes: &mut Option<watch::Receiver<u64>>,
    ) -> Result<GatewaySession, AppError> {
        if self.simulation {
            return Ok(self.simulation_session.clone());
        }
        observe_verification(gateway.status(Some(binding)), changes).await
    }

    async fn login_once(
        &mut self,
        username: String,
        password: Secret,
        expected_network: &str,
    ) -> Result<(), AppError> {
        GatewayClient::validate_credentials(&username, password.expose())
            .map_err(|error| error.into_app_error())?;
        let binding = self.verification_binding(expected_network, None).await?;
        let gateway = self.verification_gateway()?;
        let current = self
            .verification_status(&gateway, &binding, &mut None)
            .await?;
        if current.auth != AuthState::Unauthenticated {
            return Err(AppError::new(
                ErrorCode::ConfirmationRequired,
                "请确认校园网当前未登录，再使用仅本次登录",
            ));
        }
        self.verification_binding(expected_network, Some(&binding))
            .await?;
        let candidate = AccountSecret {
            id: String::new(),
            username,
            password,
        };
        let session = if self.simulation {
            self.simulate_login(&candidate)?
        } else {
            gateway
                .verify_credentials(
                    &candidate.username,
                    candidate.password.expose(),
                    Some(&binding),
                )
                .await
                .map_err(|error| error.into_app_error())?
        };
        self.verification_binding(expected_network, Some(&binding))
            .await?;
        self.snapshot.session = session;
        self.snapshot.last_success_at = Some(now_secs());
        self.snapshot.last_error = None;
        self.reconcile_auth(false).await?;
        self.temporary_login = Some((expected_network.to_owned(), candidate.username));
        self.event("login_success", "仅本次登录成功", None, None);
        Ok(())
    }

    async fn activate_account(
        &mut self,
        candidate: AccountSecret,
        expected_network: &str,
        activation: AccountActivation<'_>,
    ) -> Result<(), AppError> {
        validate_account_id(&candidate.id)?;
        GatewayClient::validate_credentials(&candidate.username, candidate.password.expose())
            .map_err(|error| error.into_app_error())?;
        if self.accounts.len() >= 32 && !self.accounts.iter().any(|a| a.id == candidate.id) {
            return Err(AppError::new(ErrorCode::InvalidInput, "最多保存 32 个账号"));
        }
        let stored_accounts = match self.vault.as_ref() {
            Some(Vault::Real(store)) => Some(store.load()?),
            Some(Vault::Simulation) => None,
            None => {
                return Err(AppError::new(
                    ErrorCode::CredentialsUnavailable,
                    "凭据存储不可用，请修复后再验证校园账号",
                ));
            }
        };
        let mut changes = self.verification_changes();
        let binding = self.verification_binding(expected_network, None).await?;
        let gateway = self.verification_gateway()?;
        let original = self
            .verification_status(&gateway, &binding, &mut changes)
            .await?;
        if original.auth == AuthState::Unknown {
            return Err(AppError::new(
                ErrorCode::GatewayUnavailable,
                "无法确认网关会话，账号验证未开始",
            ));
        }
        self.verification_binding(expected_network, Some(&binding))
            .await?;
        if matches!(
            activation,
            AccountActivation::Verify {
                allow_sign_out: false
            }
        ) && original.auth == AuthState::Authenticated
        {
            // The first-use form showed an offline session. A sign-in since
            // then must survive verification, even for the same username.
            self.snapshot.session = original;
            self.next_check = 0;
            return Err(AppError::new(
                ErrorCode::ConfirmationRequired,
                "校园网已登录，已保留当前连接。请刷新后重试",
            ));
        }
        if let AccountActivation::Traffic {
            from,
            binding: expected,
        } = activation
        {
            // Re-evaluate both identity and quota immediately before logout.
            // A reset or a concurrent session change invalidates the first sample.
            if &binding != expected
                || service::is_stopping()
                || self.traffic_pair(&original) != Some((from, candidate.id.as_str()))
            {
                self.snapshot.session = original;
                self.next_check = 0;
                return Ok(());
            }
        }
        if let AccountActivation::Switch { confirmed } = activation {
            if original.auth == AuthState::Authenticated
                && original.username.as_deref() == Some(&candidate.username)
            {
                self.select_saved_account(&candidate.id)?;
                self.temporary_login = None;
                self.snapshot.session = original;
                self.snapshot.verification_hold = false;
                self.snapshot.last_error = None;
                self.next_check = 0;
                self.reconcile_auth(false).await?;
                self.event(
                    "account_selected",
                    "已选中当前在线的账号",
                    Some(&candidate.id),
                    None,
                );
                return Ok(());
            }
            if original.auth == AuthState::Authenticated && !confirmed {
                return Err(AppError::new(
                    ErrorCode::ConfirmationRequired,
                    "当前账号已在线，请确认退出后再切换账号。远程桌面可能因此断开",
                ));
            }
        }
        let mut previous_accounts = stored_accounts
            .as_deref()
            .unwrap_or(&self.accounts)
            .iter()
            .filter(|account| {
                Some(account.username.as_str()) == original.username.as_deref()
                    && !account.password.is_empty()
            });
        let previous = previous_accounts
            .next()
            .filter(|_| previous_accounts.next().is_none())
            .cloned();
        if let AccountActivation::Traffic { from, .. } = activation {
            let accounts = stored_accounts.as_deref().unwrap_or(&self.accounts);
            let unchanged = |saved: &AccountSecret| {
                accounts.iter().any(|a| {
                    a.id == saved.id
                        && a.username == saved.username
                        && a.password.expose() == saved.password.expose()
                }) && !accounts
                    .iter()
                    .any(|a| a.id != saved.id && a.username == saved.username)
            };
            if previous.as_ref().is_none_or(|a| a.id != from)
                || !self.traffic_account(from).is_some_and(unchanged)
                || !unchanged(&candidate)
            {
                return Err(AppError::new(
                    ErrorCode::CredentialsUnavailable,
                    "账号凭据已变化，已保留当前会话",
                ));
            }
        }
        drop(stored_accounts);
        let was_held = self.snapshot.verification_hold;
        self.snapshot.verification_hold = true;
        self.recovery_started = None;
        let started = std::time::Instant::now();
        let result = self
            .test_account_credentials(
                &gateway,
                &candidate,
                &original,
                (expected_network, &binding),
                &mut changes,
            )
            .await;
        let session = match result {
            Ok(session) => session,
            Err(error) => {
                let restored = if error.code == ErrorCode::Cancelled {
                    self.snapshot.session = GatewaySession::default();
                    false
                } else {
                    self.restore_previous_session(
                        &gateway,
                        &original,
                        previous.as_ref(),
                        (expected_network, &binding),
                        &mut changes,
                    )
                    .await
                };
                self.snapshot.verification_hold =
                    was_held || !restored || original.auth != AuthState::Authenticated;
                self.next_check = 0;
                self.snapshot.state = if self.snapshot.session.auth == AuthState::Authenticated {
                    EngineState::Online
                } else if self.snapshot.verification_hold {
                    EngineState::Paused
                } else {
                    EngineState::Idle
                };
                let status = if restored && original.auth == AuthState::Authenticated {
                    "已确认原账号在线"
                } else if restored {
                    "原网络会话未登录，自动认证已暂停"
                } else {
                    "未确认恢复原会话，自动认证已暂停"
                };
                let operation = match activation {
                    AccountActivation::Verify { .. } => "账号验证失败，凭据未保存",
                    AccountActivation::Switch { .. } => "账号切换失败",
                    AccountActivation::Traffic { .. } => "流量自动切换失败",
                };
                let error = AppError::new(
                    error.code,
                    format!("{operation}。{status}。{}", error.message),
                );
                self.snapshot.last_error = Some(error.clone());
                self.event("account_verification_failed", &error.message, None, None);
                self.emit();
                return Err(error);
            }
        };
        self.snapshot.session = session;
        self.observe_online();
        self.snapshot.state = EngineState::Online;
        self.snapshot.last_success_at = Some(now_secs());
        self.snapshot.retry_count = 0;
        self.snapshot.next_retry_at = None;
        self.next_check = 0;
        let save = match activation {
            AccountActivation::Verify { .. } => self.save_verified_account(candidate),
            AccountActivation::Switch { .. } | AccountActivation::Traffic { .. } => {
                self.select_saved_account(&candidate.id)
            }
        };
        if let Err(error) = save {
            self.snapshot.last_error = Some(error.clone());
            self.emit();
            return Err(error);
        }
        self.snapshot.verification_hold = false;
        self.temporary_login = None;
        self.snapshot.last_error = None;
        self.event(
            "login_success",
            match activation {
                AccountActivation::Verify { .. } => "新凭据登录成功并已复核",
                AccountActivation::Switch { .. } => "已切换账号并确认登录",
                AccountActivation::Traffic { .. } => "网关用量达到阈值，已按顺序切换并确认登录",
            },
            self.snapshot.settings.selected_account.as_deref(),
            Some(started.elapsed().as_millis() as u64),
        );
        Ok(())
    }

    fn select_saved_account(&mut self, id: &str) -> Result<(), AppError> {
        let mut settings = self.snapshot.settings.clone();
        settings.selected_account = Some(id.to_owned());
        settings.blocked_accounts.retain(|blocked| blocked != id);
        settings.revision = settings.revision.saturating_add(1);
        persistence::write_settings(&self.paths.config_file, &settings).map_err(|_| {
            AppError::new(
                ErrorCode::Unavailable,
                "账号已登录，但当前账号设置保存失败，请检查存储后重试",
            )
        })?;
        self.snapshot.settings = settings;
        if self.failed_credential.as_deref() == Some(id) {
            self.failed_credential = None;
        }
        Ok(())
    }

    async fn logout_bound_account(
        &mut self,
        gateway: &GatewayClient,
        username: &str,
        binding: &NetworkBinding,
        changes: &mut Option<watch::Receiver<u64>>,
    ) -> Result<(), AppError> {
        if self.simulation {
            self.logout_gateway().await?;
        } else {
            self.close_online_window();
            self.snapshot.session =
                observe_verification(gateway.logout(username, Some(binding)), changes).await?;
        }
        Ok(())
    }

    async fn test_account_credentials(
        &mut self,
        gateway: &GatewayClient,
        candidate: &AccountSecret,
        original: &GatewaySession,
        (expected_network, expected_binding): (&str, &NetworkBinding),
        changes: &mut Option<watch::Receiver<u64>>,
    ) -> Result<GatewaySession, AppError> {
        if let Some(username) = original
            .username
            .as_deref()
            .filter(|_| original.auth == AuthState::Authenticated)
        {
            let binding = self
                .verification_binding(expected_network, Some(expected_binding))
                .await?;
            self.logout_bound_account(gateway, username, &binding, changes)
                .await?;
        }
        let binding = self
            .verification_binding(expected_network, Some(expected_binding))
            .await?;
        self.snapshot.state = EngineState::LoggingIn;
        self.emit();
        let session = if self.simulation {
            self.simulate_login(candidate)?
        } else {
            observe_verification(
                gateway.verify_credentials(
                    &candidate.username,
                    candidate.password.expose(),
                    Some(&binding),
                ),
                changes,
            )
            .await?
        };
        self.verification_binding(expected_network, Some(expected_binding))
            .await?;
        if changes
            .as_ref()
            .is_some_and(|changes| changes.has_changed().unwrap_or(false))
        {
            return Err(verification_network_changed());
        }
        Ok(session)
    }

    async fn restore_previous_session(
        &mut self,
        gateway: &GatewayClient,
        original: &GatewaySession,
        previous: Option<&AccountSecret>,
        (expected_network, expected_binding): (&str, &NetworkBinding),
        changes: &mut Option<watch::Receiver<u64>>,
    ) -> bool {
        // An unsuccessful or interrupted request may have changed the gateway state.
        self.snapshot.session = GatewaySession::default();
        let Ok(binding) = self
            .verification_binding(expected_network, Some(expected_binding))
            .await
        else {
            return false;
        };
        let Ok(session) = self.verification_status(gateway, &binding, changes).await else {
            return false;
        };
        self.snapshot.session = session;
        if self.snapshot.session.auth == original.auth
            && self.snapshot.session.username == original.username
        {
            return true;
        }
        let Some(previous) =
            previous.filter(|_| self.snapshot.session.auth == AuthState::Unauthenticated)
        else {
            return false;
        };
        let Ok(binding) = self
            .verification_binding(expected_network, Some(expected_binding))
            .await
        else {
            return false;
        };
        let restored = if self.simulation {
            self.simulate_login(previous)
        } else {
            observe_verification(
                gateway.login(
                    &previous.username,
                    previous.password.expose(),
                    Some(&binding),
                ),
                changes,
            )
            .await
        };
        if let Ok(session) = restored {
            if self
                .verification_binding(expected_network, Some(expected_binding))
                .await
                .is_ok()
            {
                self.snapshot.session = session;
                self.observe_online();
                return true;
            }
        }
        false
    }

    fn save_verified_account(&mut self, candidate: AccountSecret) -> Result<(), AppError> {
        let id = candidate.id.clone();
        self.detach_traffic_identity(&id, &candidate.username)?;
        let mut settings = self.snapshot.settings.clone();
        settings.selected_account = Some(id.clone());
        settings.blocked_accounts.retain(|blocked| blocked != &id);
        settings.revision = settings.revision.saturating_add(1);
        let mut accounts = self.accounts.clone();
        accounts.retain(|account| account.id != id);
        accounts.push(candidate);
        self.save_accounts(&accounts).map_err(|_| {
            AppError::new(
                ErrorCode::Unavailable,
                "新账号已登录，但凭据保存失败。请检查凭据存储后重试",
            )
        })?;
        if persistence::write_settings(&self.paths.config_file, &settings).is_err() {
            let previous = self.accounts.clone();
            if self.save_accounts(&previous).is_err() {
                self.accounts = accounts;
                self.account_metadata();
                return Err(AppError::new(
                    ErrorCode::Unavailable,
                    "新账号已登录。设置保存失败，凭据回退也失败，请检查账号存储",
                ));
            }
            return Err(AppError::new(
                ErrorCode::Unavailable,
                "新账号已登录，但设置保存失败，之前的凭据已恢复",
            ));
        }
        self.snapshot.settings = settings;
        self.accounts = accounts;
        if self.failed_credential.as_deref() == Some(&id) {
            self.failed_credential = None;
        }
        self.account_metadata();
        self.event("account_saved", "验证成功的账号已安全保存", Some(&id), None);
        Ok(())
    }
    fn check_account_revision(&self, scope: Scope, revision: u64) -> Result<(), AppError> {
        if self.snapshot.scope != scope || self.snapshot.settings.revision != revision {
            return Err(AppError::new(
                ErrorCode::Busy,
                "账号或后台设置已变化，请刷新后重新选择",
            ));
        }
        Ok(())
    }

    fn pause_for_logout(&mut self) -> Result<(), AppError> {
        // Persist intent BEFORE sending a potentially uncertain logout request.
        let mut settings = self.snapshot.settings.clone();
        settings.paused = true;
        settings.revision = settings.revision.saturating_add(1);
        persistence::write_settings(&self.paths.config_file, &settings)?;
        self.snapshot.settings = settings;
        self.snapshot.state = EngineState::Paused;
        self.emit();
        self.recovery_started = None;
        Ok(())
    }

    fn delete_saved_account(&mut self, id: &str) -> Result<(), AppError> {
        let accounts = self
            .accounts
            .iter()
            .filter(|a| a.id != id)
            .cloned()
            .collect::<Vec<_>>();
        // Commit credentials last so a settings write failure cannot delete them.
        let mut settings = self.snapshot.settings.clone();
        let detached = Self::remove_from_traffic_order(&mut settings, id);
        if settings.selected_account.as_deref() == Some(id) {
            settings.selected_account = None;
        }
        settings.revision = settings.revision.saturating_add(1);
        persistence::write_settings(&self.paths.config_file, &settings)?;
        if let Err(error) = self.save_accounts(&accounts) {
            if persistence::write_settings(&self.paths.config_file, &self.snapshot.settings)
                .is_err()
            {
                self.snapshot.settings = settings;
            }
            return Err(error);
        }
        self.snapshot.settings = settings;
        self.accounts = accounts;
        self.account_metadata();
        if detached {
            self.record_traffic_detachment(id);
        }
        Ok(())
    }

    async fn logout_and_delete_account(
        &mut self,
        id: &str,
        username: &str,
        expected_network: &str,
    ) -> Result<(), AppError> {
        if !self
            .accounts
            .iter()
            .any(|a| a.id == id && a.username == username)
        {
            return Err(AppError::new(ErrorCode::Credentials, "保存的账号已不可用"));
        }
        let mut changes = self.verification_changes();
        let previous = self.snapshot.active_binding.clone();
        let binding = self
            .verification_binding(expected_network, previous.as_ref())
            .await?;
        let gateway = self.verification_gateway()?;
        // Selection and the cached session can both differ from the online account.
        let current = self
            .verification_status(&gateway, &binding, &mut changes)
            .await?;
        self.verification_binding(expected_network, Some(&binding))
            .await?;
        if changes
            .as_ref()
            .is_some_and(|changes| changes.has_changed().unwrap_or(true))
        {
            return Err(verification_network_changed());
        }
        if current.auth != AuthState::Authenticated || current.username.as_deref() != Some(username)
        {
            self.next_check = 0;
            return Err(AppError::new(
                ErrorCode::ConfirmationRequired,
                "当前在线账号已变化，请刷新后重新确认",
            ));
        }
        self.snapshot.session = current;
        self.pause_for_logout()?;
        self.next_check = 0;
        self.logout_bound_account(&gateway, username, &binding, &mut changes)
            .await?;
        self.verification_binding(expected_network, Some(&binding))
            .await?;
        if changes
            .as_ref()
            .is_some_and(|changes| changes.has_changed().unwrap_or(true))
        {
            return Err(verification_network_changed());
        }
        if self.snapshot.session.auth != AuthState::Unauthenticated {
            return Err(AppError::new(
                ErrorCode::GatewayUnavailable,
                "未能确认登出，已保留保存的账号",
            ));
        }
        self.temporary_login = None;
        self.event("logout", "手动注销；自动认证已持续暂停", None, None);
        self.delete_saved_account(id)?;
        self.event("account_deleted", "已登出并删除保存的账号", Some(id), None);
        Ok(())
    }

    pub async fn execute(
        &mut self,
        command: Command,
        caller: &Caller,
    ) -> Result<ReplyData, AppError> {
        caller.check_scope(self.snapshot.scope)?;
        match command {
            Command::Status => {}
            Command::Check => {
                let result = self.check(true).await;
                read_until_stop(self.health_check(), service::stopped()).await?;
                result?;
            }
            Command::ProbeIpv6 => {
                self.cancel_health_check();
                let mut health = self.snapshot.health.clone();
                if self.simulation {
                    health.ipv6_checked_at = Some(now_secs());
                } else {
                    let interfaces = bitnet_platform::network::interfaces_with_policy(true)
                        .await
                        .unwrap_or_default();
                    let binding = self.snapshot.active_binding.as_ref();
                    let interface = binding.and_then(|binding| {
                        interfaces.iter().find(|adapter| {
                            adapter.id == binding.interface_id
                                && adapter.index == binding.interface_index
                        })
                    });
                    read_until_stop(
                        crate::health_probe::run_ipv6(
                            &self.snapshot.settings,
                            interface,
                            &interfaces,
                            &mut health,
                        ),
                        service::stopped(),
                    )
                    .await?;
                }
                self.snapshot.health = health;
                self.last_health_finished = Some(Instant::now());
                self.next_health = now_secs() + self.snapshot.settings.health_interval_secs;
            }
            Command::ObserveIpv6 { check_external } => {
                let now = Instant::now();
                self.ipv6_observe_until = Some(now + Duration::from_secs(6));
                self.sample_connection_ipv6(now);
                if check_external
                    && self
                        .last_health_finished
                        .is_none_or(|at| now.duration_since(at) >= Duration::from_secs(10))
                {
                    self.start_health_check();
                }
            }
            Command::Pause => {
                self.snapshot.settings.paused = true;
                self.persist()?;
                self.snapshot.state = EngineState::Paused;
                self.event("paused", "用户暂停自动认证", None, None);
            }
            Command::Resume => {
                self.snapshot.settings.paused = false;
                self.snapshot.settings.automatic = true;
                self.failed_credential = None;
                self.persist()?;
                self.snapshot.verification_hold = false;
                self.check(true).await?;
            }
            Command::EnableAutomatic { expected_network } => {
                self.enable_automatic(&expected_network).await?;
            }
            Command::SetNetworkPermission {
                expected_network,
                allow,
            } => {
                self.check(false).await?;
                if self.snapshot.environment == Environment::NonCampus
                    || self.snapshot.session.auth == AuthState::Unknown
                {
                    return Err(AppError::new(
                        ErrorCode::Network,
                        "当前网络不可用于校园网登录",
                    ));
                }
                let generation = self.snapshot.network_generation;
                self.refresh_network().await?;
                if generation != self.snapshot.network_generation
                    || network_fingerprint(&self.snapshot).as_deref() != Some(&expected_network)
                    || uses_system_authentication(&self.snapshot)
                    || ignored_network(&self.snapshot.settings, active_interface(&self.snapshot))
                {
                    return Err(AppError::new(
                        ErrorCode::ConfirmationRequired,
                        "当前网络已变化，请重新确认",
                    ));
                }
                let mut settings = self.snapshot.settings.clone();
                remember_network(
                    &self.snapshot,
                    &mut settings,
                    expected_network.clone(),
                    allow,
                )?;
                settings.revision = settings.revision.saturating_add(1);
                persistence::write_settings(&self.paths.config_file, &settings)?;
                self.snapshot.settings = settings;
                self.snapshot.network_trusted = allow;
                self.snapshot.last_error = None;
                self.next_check = 0;
                self.event(
                    "network_trust",
                    if allow {
                        "已允许在当前网络自动登录"
                    } else {
                        "已拒绝在当前网络自动登录"
                    },
                    None,
                    None,
                );
                if allow {
                    let login = async {
                        self.check(false).await?;
                        if generation != self.snapshot.network_generation
                            || network_fingerprint(&self.snapshot).as_deref()
                                != Some(&expected_network)
                            || !self.snapshot.network_trusted
                        {
                            return Err(verification_network_changed());
                        }
                        self.reconcile_auth(true).await
                    };
                    if let Err(mut error) = login.await {
                        error.message =
                            format!("网络信任已保存。本次登录未完成：{}", error.message);
                        return Err(error);
                    }
                }
            }
            Command::ForgetNetworkPermission { fingerprint } => {
                let mut settings = self.snapshot.settings.clone();
                settings
                    .trusted_networks
                    .retain(|known| known != &fingerprint);
                settings
                    .network_permissions
                    .retain(|record| record.fingerprint != fingerprint);
                if settings != self.snapshot.settings {
                    settings.revision = settings.revision.saturating_add(1);
                    persistence::write_settings(&self.paths.config_file, &settings)?;
                    self.snapshot.settings = settings;
                    self.refresh_network().await?;
                    self.next_check = 0;
                }
            }
            Command::TrustNetwork { trusted } => {
                self.check(false).await?;
                if uses_system_authentication(&self.snapshot) {
                    return Err(AppError::new(
                        ErrorCode::InvalidInput,
                        SYSTEM_AUTHENTICATION_MESSAGE,
                    ));
                }
                let key = network_fingerprint(&self.snapshot).ok_or_else(|| {
                    AppError::new(ErrorCode::Network, "请先连接网络并确认认证网关可用")
                })?;
                let mut settings = self.snapshot.settings.clone();
                if trusted {
                    remember_network(&self.snapshot, &mut settings, key, true)?;
                } else {
                    settings.trusted_networks.retain(|known| known != &key);
                    settings
                        .network_permissions
                        .retain(|record| record.fingerprint != key);
                }
                settings.revision = settings.revision.saturating_add(1);
                persistence::write_settings(&self.paths.config_file, &settings)?;
                self.snapshot.settings = settings;
                self.snapshot.network_trusted = trusted;
                self.next_check = 0;
                self.event(
                    "network_trust",
                    if trusted {
                        "用户已允许在当前网络自动认证"
                    } else {
                        "已取消当前网络的自动认证许可"
                    },
                    None,
                    None,
                );
            }
            Command::ProfileSave { id, name } => {
                if id.is_empty()
                    || id.len() > 64
                    || !id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                    || name.trim().is_empty()
                    || name.len() > 128
                {
                    return Err(AppError::new(ErrorCode::InvalidInput, "环境标识或名称无效"));
                }
                let mut settings = self.snapshot.settings.clone();
                settings.profiles.retain(|p| p.id != id);
                settings.profiles.push(NetworkProfile {
                    id: id.clone(),
                    name,
                    gateway: settings.gateway.clone(),
                    interface_id: settings.interface_id.clone(),
                    interface_ssid: settings.interface_ssid.clone(),
                    account_id: settings.selected_account.clone(),
                    rules: settings.rules.clone(),
                });
                settings.active_profile = Some(id);
                settings.validate()?;
                self.snapshot.settings = settings;
                self.persist()?;
                self.event("profile_saved", "当前认证环境已保存", None, None);
            }
            Command::ProfileSelect { id } => {
                let profile = self
                    .snapshot
                    .settings
                    .profiles
                    .iter()
                    .find(|p| p.id == id)
                    .cloned()
                    .ok_or_else(|| AppError::new(ErrorCode::InvalidInput, "认证环境不存在"))?;
                if self.snapshot.scope == Scope::System
                    && profile.gateway != self.snapshot.settings.gateway
                    && !caller.administrator
                {
                    return Err(AppError::new(
                        ErrorCode::PermissionDenied,
                        "切换后台认证目标需要管理员授权",
                    ));
                }
                let gateway =
                    GatewayClient::new(profile.gateway.clone()).map_err(|e| e.into_app_error())?;
                self.snapshot.settings.gateway = profile.gateway;
                self.snapshot.settings.interface_id = profile.interface_id;
                self.snapshot.settings.interface_ssid = profile.interface_ssid;
                self.snapshot.settings.selected_account = profile.account_id;
                self.snapshot.settings.rules = profile.rules;
                self.snapshot.settings.active_profile = Some(id);
                self.persist()?;
                self.gateway = gateway;
                self.snapshot.session = GatewaySession::default();
                self.snapshot.environment = Environment::Unknown;
                self.snapshot.network_trusted = false;
                self.stable_checks = 0;
                self.next_check = 0;
                self.event(
                    "profile_selected",
                    "已切换认证环境，等待重新检查",
                    None,
                    None,
                );
            }
            Command::ProfileDelete { id } => {
                self.snapshot.settings.profiles.retain(|p| p.id != id);
                if self.snapshot.settings.active_profile.as_ref() == Some(&id) {
                    self.snapshot.settings.active_profile = None;
                }
                self.persist()?;
                self.event("profile_deleted", "已删除保存的认证环境", None, None);
            }
            Command::Login {
                account_id,
                force,
                confirmed,
            } => {
                self.check_network(false, true).await?;
                if uses_system_authentication(&self.snapshot) {
                    return Err(AppError::new(
                        ErrorCode::InvalidInput,
                        SYSTEM_AUTHENTICATION_MESSAGE,
                    ));
                }
                if self.snapshot.active_binding.is_none() {
                    return Err(AppError::new(
                        ErrorCode::Network,
                        "没有可安全使用的认证出口，请检查网络或选择网卡",
                    ));
                }
                if !self.snapshot.network_trusted && !confirmed {
                    return Err(AppError::new(
                        ErrorCode::ConfirmationRequired,
                        "此网络尚未确认；请确认本次登录，或先信任当前网络",
                    ));
                }
                if self.snapshot.session.auth == AuthState::Authenticated {
                    let requested = self
                        .selected(self.snapshot.active_binding.as_ref(), account_id.as_deref())?;
                    if !force
                        && requested.is_some_and(|a| {
                            self.snapshot.session.username.as_deref() != Some(&a.username)
                        })
                    {
                        return Err(AppError::new(
                            ErrorCode::ConfirmationRequired,
                            "已有其他账号在线；切换账号需要确认强制重新认证",
                        ));
                    }
                    if !force {
                        return Ok(ReplyData::Snapshot(Box::new(self.snapshot.clone())));
                    }
                    if !confirmed {
                        return Err(AppError::new(
                            ErrorCode::ConfirmationRequired,
                            "强制重新认证可能影响共享连接，请确认",
                        ));
                    }
                    self.logout_gateway().await?;
                }
                self.snapshot.settings.paused = false;
                self.persist()?;
                self.failed_credential = None;
                self.login_selected(account_id.as_deref()).await?;
                self.snapshot.verification_hold = false;
            }
            Command::LoginOnce {
                username,
                password,
                expected_network,
            } => {
                self.login_once(username, password, &expected_network)
                    .await?;
            }
            Command::Logout { confirmed } => {
                if !confirmed {
                    return Err(AppError::new(
                        ErrorCode::ConfirmationRequired,
                        "注销可能影响共享此认证的设备，请确认",
                    ));
                }
                let network = self.refresh_network().await;
                if network.is_ok() && uses_system_authentication(&self.snapshot) {
                    return Err(AppError::new(
                        ErrorCode::InvalidInput,
                        SYSTEM_AUTHENTICATION_MESSAGE,
                    ));
                }
                self.pause_for_logout()?;
                network?;
                self.logout_gateway().await?;
                self.snapshot.state = EngineState::Paused;
                self.event("logout", "手动注销；自动认证已持续暂停", None, None);
            }
            Command::AccountPut {
                id,
                username,
                password,
            } => {
                validate_account_id(&id)?;
                if username.trim().is_empty()
                    || username.len() > 128
                    || password.is_empty()
                    || password.expose().len() > 1024
                {
                    return Err(AppError::new(
                        ErrorCode::InvalidInput,
                        "账号标识、用户名或密码无效",
                    ));
                }
                let mut accounts = self.accounts.clone();
                accounts.retain(|a| a.id != id);
                if accounts.len() >= 32 {
                    return Err(AppError::new(ErrorCode::InvalidInput, "最多保存 32 个账号"));
                }
                self.detach_traffic_identity(&id, &username)?;
                accounts.push(AccountSecret {
                    id: id.clone(),
                    username,
                    password,
                });
                self.save_accounts(&accounts)?;
                self.accounts = accounts;
                if self.snapshot.settings.selected_account.is_none() {
                    self.snapshot.settings.selected_account = Some(id.clone());
                }
                self.snapshot
                    .settings
                    .blocked_accounts
                    .retain(|blocked| blocked != &id);
                self.persist()?;
                if self.failed_credential.as_ref() == Some(&id) {
                    self.failed_credential = None;
                }
                self.snapshot.last_error = None;
                self.next_check = 0;
                self.account_metadata();
                self.event("account_saved", "账号凭据已安全更新", Some(&id), None);
            }
            Command::VerifyAccount {
                id,
                username,
                password,
                expected_network,
                allow_sign_out,
            } => {
                self.activate_account(
                    AccountSecret {
                        id,
                        username,
                        password,
                    },
                    &expected_network,
                    AccountActivation::Verify { allow_sign_out },
                )
                .await?;
            }
            Command::AccountDelete { id } => {
                self.delete_saved_account(&id)?;
                self.event(
                    "account_deleted",
                    "已删除保存的账号；现有会话保持不变",
                    Some(&id),
                    None,
                );
            }
            Command::LogoutAndDeleteAccount {
                id,
                expected_username,
                expected_network,
                expected_scope,
                expected_revision,
            } => {
                self.check_account_revision(expected_scope, expected_revision)?;
                self.logout_and_delete_account(&id, &expected_username, &expected_network)
                    .await?;
            }
            Command::AccountSelect { id } => {
                if !self.accounts.iter().any(|a| a.id == id) {
                    return Err(AppError::new(ErrorCode::InvalidInput, "账号不存在"));
                }
                self.snapshot.settings.selected_account = Some(id);
                self.persist()?;
                self.failed_credential = None;
                self.next_check = 0;
            }
            Command::SetTrafficSwitch {
                rule,
                expected_scope,
                expected_revision,
            } => {
                self.set_traffic_switch(rule, expected_scope, expected_revision)?;
            }
            Command::SwitchAccount {
                id,
                expected_network,
                expected_scope,
                expected_revision,
                confirmed,
            } => {
                self.check_account_revision(expected_scope, expected_revision)?;
                let candidate = self
                    .accounts
                    .iter()
                    .find(|account| account.id == id)
                    .filter(|account| !account.password.is_empty())
                    .cloned()
                    .ok_or_else(|| AppError::new(ErrorCode::Credentials, "保存的账号已不可用"))?;
                self.activate_account(
                    candidate,
                    &expected_network,
                    AccountActivation::Switch { confirmed },
                )
                .await?;
            }
            Command::SettingsPut {
                mut settings,
                expected_revision,
            } => {
                // The authority to end an online session is local to this engine.
                settings.traffic_switch = self.snapshot.settings.traffic_switch.clone();
                settings.validate()?;
                if expected_revision != self.snapshot.settings.revision {
                    return Err(AppError::new(
                        ErrorCode::Busy,
                        "设置已被其他用户修改，请刷新后重试",
                    ));
                }
                if self.snapshot.scope == Scope::System
                    && settings.gateway != self.snapshot.settings.gateway
                    && !caller.administrator
                {
                    return Err(AppError::new(
                        ErrorCode::PermissionDenied,
                        "修改后台认证目标需要管理员授权",
                    ));
                }
                // Runtime safety intent is not an importable preference.
                settings.blocked_accounts = self.snapshot.settings.blocked_accounts.clone();
                settings.paused = self.snapshot.settings.paused;
                settings.network_permissions = self.snapshot.settings.network_permissions.clone();
                settings
                    .trusted_networks
                    .retain(|key| self.snapshot.settings.trusted_networks.contains(key));
                settings.network_permissions.retain(|record| {
                    !record.allowed || settings.trusted_networks.contains(&record.fingerprint)
                });
                let gateway =
                    GatewayClient::new(settings.gateway.clone()).map_err(|e| e.into_app_error())?;
                if self.snapshot.scope == Scope::User {
                    if !self.simulation
                        && settings.user_autostart != self.snapshot.settings.user_autostart
                    {
                        crate::maintenance::execute(
                            Scope::User,
                            crate::maintenance::MaintenanceAction::SetAutostart {
                                enabled: settings.user_autostart,
                            },
                            false,
                        )
                        .await?;
                    }
                    if !self.simulation
                        && settings.gui_autostart != self.snapshot.settings.gui_autostart
                    {
                        crate::maintenance::execute(
                            Scope::User,
                            crate::maintenance::MaintenanceAction::SetGuiAutostart {
                                enabled: settings.gui_autostart,
                            },
                            false,
                        )
                        .await?;
                    }
                } else if settings.user_autostart != self.snapshot.settings.user_autostart
                    || settings.gui_autostart != self.snapshot.settings.gui_autostart
                {
                    return Err(AppError::new(
                        ErrorCode::InvalidInput,
                        "登录时启动是个人设置，请通过用户端维护配置；共享后台启动由服务管理控制",
                    ));
                }
                settings.revision = self.snapshot.settings.revision.saturating_add(1);
                persistence::write_settings(&self.paths.config_file, &settings)?;
                if settings.health_targets != self.snapshot.settings.health_targets
                    || settings.ipv6_targets != self.snapshot.settings.ipv6_targets
                    || settings.health_expectations != self.snapshot.settings.health_expectations
                    || settings.request_timeout_secs != self.snapshot.settings.request_timeout_secs
                    || settings.language != self.snapshot.settings.language
                {
                    self.snapshot.health = HealthStatus::default();
                    self.next_health = 0;
                }
                self.snapshot.settings = settings;
                self.gateway = gateway;
                self.next_check = 0;
            }
            Command::History { .. }
            | Command::HistorySince { .. }
            | Command::HistoryBefore { .. } => {
                return self
                    .history
                    .as_ref()
                    .ok_or_else(|| AppError::new(ErrorCode::Unavailable, "历史数据库不可用"))?
                    .read_events(&command);
            }
            Command::LogSize => {
                let bytes = engine_log_files(&self.paths.log_dir)?
                    .iter()
                    .fold(0_u64, |bytes, (_, size)| bytes.saturating_add(*size));
                return Ok(ReplyData::LogSize {
                    scope: self.snapshot.scope,
                    bytes,
                });
            }
            Command::ClearLogs { expected_scope } => {
                if self.snapshot.scope != expected_scope {
                    return Err(AppError::new(
                        ErrorCode::Busy,
                        "当前后台已切换，请重新查看日志大小",
                    ));
                }
                if expected_scope == Scope::System && !caller.administrator {
                    return Err(AppError::new(
                        ErrorCode::PermissionDenied,
                        "请以管理员身份打开 BitNet，再清除系统后台的诊断日志",
                    ));
                }
                let mut bytes = 0_u64;
                for (path, size) in engine_log_files(&self.paths.log_dir)? {
                    match std::fs::remove_file(path) {
                        Ok(()) => bytes = bytes.saturating_add(size),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(_) => {
                            return Err(AppError::new(
                                ErrorCode::Unavailable,
                                "无法清除全部诊断日志，请重新读取大小后再试",
                            ));
                        }
                    }
                }
                return Ok(ReplyData::LogsCleared {
                    scope: expected_scope,
                    bytes,
                });
            }
            Command::Statistics => {
                let statistics = self
                    .history
                    .as_ref()
                    .ok_or_else(|| AppError::new(ErrorCode::Unavailable, "历史数据库不可用"))?
                    .statistics_with_window(self.online_window)?;
                return Ok(ReplyData::Statistics(statistics));
            }
            Command::Diagnose => return Ok(ReplyData::Diagnostics(self.diagnostics())),
            Command::ExportSettings => {
                let mut portable = self.snapshot.settings.clone();
                portable.network_permissions.clear();
                portable.traffic_switch = None;
                return Ok(ReplyData::Settings(Box::new(portable)));
            }
            Command::Shutdown => {
                if self.snapshot.scope == Scope::System && !caller.administrator {
                    return Err(AppError::new(
                        ErrorCode::PermissionDenied,
                        "停止系统后台需要管理员授权；暂停认证无需管理员",
                    ));
                }
                self.stopping = true;
                self.snapshot.state = EngineState::Stopping;
            }
        }
        self.emit();
        Ok(ReplyData::Snapshot(Box::new(self.snapshot.clone())))
    }
    async fn logout_gateway(&mut self) -> Result<(), AppError> {
        self.close_online_window();
        if self.simulation {
            self.simulation_session = GatewaySession {
                auth: AuthState::Unauthenticated,
                ip: Some(Ipv4Addr::LOCALHOST),
                ..Default::default()
            };
            self.snapshot.session = self.simulation_session.clone();
            return Ok(());
        }
        let username = self
            .snapshot
            .session
            .username
            .clone()
            .or_else(|| {
                self.selected(self.snapshot.active_binding.as_ref(), None)
                    .ok()
                    .flatten()
                    .map(|a| a.username.clone())
            })
            .unwrap_or_default();
        self.snapshot.session = self
            .gateway
            .logout(&username, self.snapshot.active_binding.as_ref())
            .await
            .map_err(|e| e.into_app_error())?;
        Ok(())
    }
    fn diagnostics(&self) -> serde_json::Value {
        serde_json::json!({"version":APP_VERSION,"api_version":API_VERSION,"platform":std::env::consts::OS,"architecture":std::env::consts::ARCH,"scope":self.snapshot.scope,"state":self.snapshot.state,"environment":self.snapshot.environment,"network_trusted":self.snapshot.network_trusted,"health":self.snapshot.health.redacted(),"interface_count":self.snapshot.interfaces.len(),"selected_interface":self.snapshot.active_binding.as_ref().map(|_|"[redacted]"),"network_generation":self.snapshot.network_generation,"retry_count":self.snapshot.retry_count,"next_retry_at":self.snapshot.next_retry_at,"last_error_code":self.snapshot.last_error.as_ref().map(|e|e.code),"credential_store_available":self.vault.is_some(),"history_available":self.history.is_some(),"service":{"installed":self.snapshot.service.installed,"running":self.snapshot.service.running,"enabled":self.snapshot.service.enabled},"update_feed_configured":crate::maintenance::updates::UpdateConfig::configured(),"simulation":self.simulation,"limitations":["报告不包含密码、协议认证材料、用户名或完整IP；网络诊断不会修改系统设置。"]})
    }
    fn sample_connection_ipv6(&mut self, now: Instant) {
        if self
            .ipv6_local_sampled_at
            .is_some_and(|last| now.duration_since(last) < Duration::from_secs(5))
        {
            return;
        }
        self.ipv6_local_sampled_at = Some(now);
        if self.simulation {
            return;
        }
        let Ok(interfaces) = bitnet_platform::network::interfaces() else {
            self.snapshot.connection_ipv6 = ConnectionIpv6::default();
            return;
        };
        self.snapshot.connection_ipv6 = connection_ipv6(bound_interface(
            &interfaces,
            self.snapshot.active_binding.as_ref(),
        ));
    }

    fn cancel_health_check(&mut self) {
        if let Some(job) = self.health_job.take() {
            job.task.abort();
        }
    }

    fn start_health_check(&mut self) {
        self.cancel_health_check();
        let input = HealthInput::capture(&self.snapshot, self.simulation);
        let context = input.context;
        self.health_job = Some(HealthJob {
            context,
            task: tokio::spawn(input.run()),
        });
    }

    async fn health_check(&mut self) {
        self.cancel_health_check();
        let input = HealthInput::capture(&self.snapshot, self.simulation);
        self.apply_health_result(input.context, input.run().await);
    }

    fn apply_health_result(&mut self, context: HealthContext, health: Option<HealthStatus>) {
        if context != HealthContext::from(&self.snapshot) {
            return;
        }
        self.last_health_finished = Some(Instant::now());
        self.next_health = now_secs() + self.snapshot.settings.health_interval_secs;
        let Some(health) = health else {
            return;
        };
        let internet_before = self.snapshot.health.internet.clone();
        self.snapshot.health = health;
        if self.simulation || !context.full {
            return;
        }
        if self.snapshot.settings.log_level == "debug" {
            let health = self.snapshot.health.redacted();
            for probe in &health.health_probes {
                self.record_probe("health_probe", "互联网探测", probe.elapsed_ms, probe);
            }
            if let Some(probe) = &health.dns_probe {
                self.record_probe("dns_probe", "DNS 探测", probe.elapsed_ms, probe);
            }
            for probe in &health.ipv6_probes {
                let result = crate::diagnostics::probe_result(
                    probe,
                    self.snapshot.settings.language == "en",
                );
                let message = format!("IPv6 #{} · {result}", probe.target);
                self.record_probe("ipv6_probe", &message, probe.elapsed_ms, probe);
            }
        }
        if self.snapshot.health.internet == Health::Degraded {
            self.next_health = now_secs() + 30.min(self.snapshot.settings.health_interval_secs);
            self.snapshot.state = EngineState::NetworkDegraded;
            let (mut message, evidence) =
                crate::health_probe::degraded_event(&self.snapshot.settings, &self.snapshot.health);
            if self
                .snapshot
                .last_error
                .as_ref()
                .is_some_and(|error| error.code == ErrorCode::GatewayUnavailable)
            {
                message = if self.snapshot.settings.language == "en" {
                    message.replacen(
                        "Signed in. ",
                        "Last confirmed signed in. Gateway status is unavailable. ",
                        1,
                    )
                } else {
                    message.replacen(
                        "校园网已登录。",
                        "上次确认校园网已登录，当前网关状态待复核。",
                        1,
                    )
                };
            }
            let mut details = self.event_context("warning");
            details["health"] = evidence;
            self.write_event("warning", "health_degraded", &message, None, None, &details);
        } else if self.snapshot.health.internet == Health::Healthy {
            if self.snapshot.state == EngineState::NetworkDegraded {
                self.snapshot.state = EngineState::Online;
            }
            if matches!(internet_before, Health::Degraded | Health::Unavailable) {
                let (_, evidence) = crate::health_probe::degraded_event(
                    &self.snapshot.settings,
                    &self.snapshot.health,
                );
                let mut details = self.event_context("info");
                details["health"] = evidence;
                self.write_event(
                    "info",
                    "health_recovered",
                    "互联网检测已恢复",
                    None,
                    None,
                    &details,
                );
            }
        }
    }
    fn record_probe(
        &self,
        kind: &str,
        message: &str,
        duration: u64,
        observation: &impl serde::Serialize,
    ) {
        let mut details = self.event_context("debug");
        details["observation"] = serde_json::json!(observation);
        self.write_event("debug", kind, message, None, Some(duration), &details);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct HealthContext {
    generation: u64,
    revision: u64,
    full: bool,
}

impl From<&Snapshot> for HealthContext {
    fn from(snapshot: &Snapshot) -> Self {
        Self {
            generation: snapshot.network_generation,
            revision: snapshot.settings.revision,
            full: snapshot.environment != Environment::NonCampus
                && snapshot.session.auth == AuthState::Authenticated,
        }
    }
}

struct HealthJob {
    context: HealthContext,
    task: tokio::task::JoinHandle<Option<HealthStatus>>,
}

struct HealthInput {
    context: HealthContext,
    settings: Settings,
    binding: Option<NetworkBinding>,
    interfaces: Vec<NetworkInterface>,
    previous: HealthStatus,
    simulation: bool,
    non_campus: bool,
}

impl HealthInput {
    fn capture(snapshot: &Snapshot, simulation: bool) -> Self {
        Self {
            context: snapshot.into(),
            settings: snapshot.settings.clone(),
            binding: snapshot.active_binding.clone(),
            interfaces: snapshot.interfaces.clone(),
            previous: snapshot.health.clone(),
            simulation,
            non_campus: snapshot.environment == Environment::NonCampus,
        }
    }

    async fn run(self) -> Option<HealthStatus> {
        if self.simulation {
            return (!self.non_campus).then(|| HealthStatus {
                internet: Health::Healthy,
                dns: Health::Healthy,
                ipv6: Health::Unknown,
                checked_at: Some(now_secs()),
                ..HealthStatus::default()
            });
        }
        let interface = bound_interface(&self.interfaces, self.binding.as_ref());
        if self.context.full {
            return Some(
                crate::health_probe::run(&self.settings, interface, &self.interfaces).await,
            );
        }
        let mut health = self.previous;
        crate::health_probe::run_ipv6(&self.settings, interface, &self.interfaces, &mut health)
            .await;
        Some(health)
    }
}

fn bound_interface<'a>(
    interfaces: &'a [NetworkInterface],
    binding: Option<&NetworkBinding>,
) -> Option<&'a NetworkInterface> {
    let binding = binding?;
    interfaces.iter().find(|adapter| {
        adapter.id == binding.interface_id && adapter.index == binding.interface_index
    })
}

fn connection_ipv6(interface: Option<&NetworkInterface>) -> ConnectionIpv6 {
    let Some(interface) = interface else {
        return ConnectionIpv6::default();
    };
    if interface.ipv6_enabled == Some(false) {
        return ConnectionIpv6 {
            status: LocalIpv6Status::Disabled,
            ..ConnectionIpv6::default()
        };
    }
    let mut addresses: Vec<_> = interface
        .ipv6_details
        .iter()
        .filter(|info| is_public_ipv6(info.address))
        .cloned()
        .collect();
    // Some older inventories only carry address strings, without DAD state.
    for address in interface
        .ipv6
        .iter()
        .copied()
        .filter(|ip| is_public_ipv6(*ip))
    {
        if !addresses.iter().any(|info| info.address == address) {
            addresses.push(Ipv6AddressInfo::unknown(address));
        }
    }
    let has_preferred_global = addresses
        .iter()
        .any(|info| info.state == Ipv6AddressState::Preferred);
    let mut static_ulas = interface.ipv6_details.iter().filter(|info| {
        info.address.is_unique_local()
            && !info.temporary
            && (info.prefix_origin == Ipv6Origin::Manual
                || info.suffix_origin == Ipv6Origin::Manual)
    });
    let single_static_ula = static_ulas
        .next()
        .is_some_and(|info| info.state == Ipv6AddressState::Preferred)
        && static_ulas.next().is_none();
    addresses.sort_by_key(|info| (info.state != Ipv6AddressState::Preferred, !info.temporary));
    ConnectionIpv6 {
        status: if has_preferred_global || single_static_ula {
            LocalIpv6Status::Normal
        } else {
            LocalIpv6Status::Pending
        },
        addresses,
    }
}

fn log_rank(level: &str) -> u8 {
    match level {
        "error" => 0,
        "warning" => 1,
        "info" => 2,
        _ => 3,
    }
}

fn append_engine_log(
    directory: &std::path::Path,
    value: &serde_json::Value,
) -> std::io::Result<()> {
    std::fs::create_dir_all(directory)?;
    let path = directory.join(ENGINE_LOG_FILES[0]);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 5 * 1024 * 1024) {
        for files in ENGINE_LOG_FILES.windows(2).rev() {
            let from = directory.join(files[0]);
            let to = directory.join(files[1]);
            if to.exists() {
                let _ = std::fs::remove_file(&to);
            }
            let _ = std::fs::rename(from, to);
        }
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    let mut line = value.to_string();
    line.push('\n');
    file.write_all(line.as_bytes())
}

// Lifecycle diagnostics live in the rotated log, not the network history.
// They must be available after the engine, IPC and tracing have shut down.
#[cfg(windows)]
pub fn service_phase(stage: &'static str) {
    let Some(details) = service::service_timing(stage) else {
        return;
    };
    let record = service_record(details);
    if !bitnet_platform::paths(Scope::System).is_ok_and(|paths| {
        crate::maintenance::reject_links(&paths.log_dir.join(ENGINE_LOG_FILES[0])).is_ok()
            && append_engine_log(&paths.log_dir, &record).is_ok()
    }) {
        crate::os_log::write("info", &record.to_string());
    }
}

#[cfg(windows)]
fn service_record(details: serde_json::Value) -> serde_json::Value {
    let at = now_ms();
    serde_json::json!({
        "at": at / 1000, "at_ms": at, "level": "info",
        "kind": "service_timing", "message": details["stage"], "details": details,
    })
}

fn engine_log_files(
    directory: &std::path::Path,
) -> Result<Vec<(std::path::PathBuf, u64)>, AppError> {
    crate::maintenance::reject_links(directory)?;
    let mut files = Vec::new();
    for name in ENGINE_LOG_FILES {
        let path = directory.join(name);
        crate::maintenance::reject_links(&path)?;
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() => files.push((path, metadata.len())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => {
                return Err(AppError::new(
                    ErrorCode::Unavailable,
                    "无法读取诊断日志文件",
                ));
            }
        }
    }
    Ok(files)
}

fn prune_logs(directory: &std::path::Path, days: u32) {
    use std::io::Read;
    let maximum_age = Duration::from_secs(u64::from(days) * 86400);
    let before = now_secs().saturating_sub(maximum_age.as_secs());
    for name in ENGINE_LOG_FILES {
        let path = directory.join(name);
        if std::fs::symlink_metadata(&path).is_ok_and(|m| !m.file_type().is_file()) {
            continue;
        }
        if std::fs::metadata(&path)
            .ok()
            .filter(|m| m.is_file())
            .and_then(|m| m.modified().ok())
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age > maximum_age)
        {
            let _ = std::fs::remove_file(path);
            continue;
        }
        // File mtime alone cannot expire old events in a quiet, continually
        // appended log. Filter each bounded file by the event's own timestamp.
        let Ok(file) = File::open(&path) else {
            continue;
        };
        let mut original = Vec::new();
        if file
            .take(6 * 1024 * 1024 + 1)
            .read_to_end(&mut original)
            .is_err()
            || original.len() > 6 * 1024 * 1024
        {
            continue;
        }
        let mut retained = Vec::with_capacity(original.len());
        let mut changed = false;
        for line in original.split_inclusive(|byte| *byte == b'\n') {
            let expired = line.len() <= 16384
                && serde_json::from_slice::<serde_json::Value>(line)
                    .ok()
                    .and_then(|event| event.get("at")?.as_u64())
                    .is_some_and(|at| at < before);
            if expired {
                changed = true;
            } else {
                retained.extend_from_slice(line);
            }
        }
        if changed {
            let _ = persistence::atomic_write(&path, &retained);
        }
    }
}

fn stable_check_delay(stable_checks: u32, maximum: u64) -> u64 {
    10u64
        .saturating_mul(1u64 << stable_checks.saturating_sub(1).min(16))
        .min(maximum)
}

fn active_interface(snapshot: &Snapshot) -> Option<&NetworkInterface> {
    let binding = snapshot.active_binding.as_ref()?;
    snapshot
        .interfaces
        .iter()
        .find(|interface| interface.id == binding.interface_id)
}

fn validate_account_id(id: &str) -> Result<(), AppError> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-' || ch == b'_')
    {
        return Err(AppError::new(
            ErrorCode::InvalidInput,
            "账号标识、用户名或密码无效",
        ));
    }
    Ok(())
}

fn verification_network_changed() -> AppError {
    AppError::new(ErrorCode::Cancelled, "当前网络已变化，请检查网卡并重新确认")
}

async fn observe_verification<T>(
    operation: impl std::future::Future<Output = Result<T, bitnet_gateway::GatewayError>>,
    changes: &mut Option<watch::Receiver<u64>>,
) -> Result<T, AppError> {
    if let Some(changes) = changes {
        tokio::select! {
            biased;
            _ = changes.changed() => Err(verification_network_changed()),
            result = operation => result.map_err(|error| error.into_app_error()),
        }
    } else {
        operation.await.map_err(|error| error.into_app_error())
    }
}

/// Reports whether the active wireless interface is on BIT-mobile.
pub fn uses_system_authentication(snapshot: &Snapshot) -> bool {
    active_interface(snapshot).is_some_and(|interface| {
        interface.wireless && interface.ssid.as_deref() == Some("BIT-mobile")
    })
}

/// Identifies the connection context displayed for network-trust confirmation.
pub fn network_fingerprint(snapshot: &Snapshot) -> Option<String> {
    let binding = snapshot.active_binding.as_ref()?;
    let interface = active_interface(snapshot)?;
    fingerprint_for(&snapshot.settings.gateway, interface, binding)
}

pub fn fingerprint_for(
    gateway: &GatewayConfig,
    interface: &NetworkInterface,
    binding: &NetworkBinding,
) -> Option<String> {
    use sha2::{Digest, Sha256};
    let octets = binding.source_ip.octets();
    let context = serde_json::to_vec(&(
        &gateway.base_url,
        &interface.id,
        &interface.ssid,
        interface.gateway,
        &octets[..3],
    ))
    .ok()?;
    let mut hash = Sha256::new();
    hash.update(context);
    if gateway.request_ip.is_some() || gateway.dumb_terminal {
        hash.update(serde_json::to_vec(&(gateway.request_ip, gateway.dumb_terminal)).ok()?);
    }
    Some(format!("{:x}", hash.finalize()))
}

pub fn network_permission_denied(snapshot: &Snapshot) -> bool {
    network_fingerprint(snapshot).is_some_and(|fingerprint| {
        snapshot
            .settings
            .network_permissions
            .iter()
            .any(|record| record.fingerprint == fingerprint && !record.allowed)
    })
}

fn remember_network(
    snapshot: &Snapshot,
    settings: &mut Settings,
    fingerprint: String,
    allowed: bool,
) -> Result<(), AppError> {
    let interface = active_interface(snapshot).ok_or_else(verification_network_changed)?;
    settings.trusted_networks.retain(|key| key != &fingerprint);
    settings
        .network_permissions
        .retain(|record| record.fingerprint != fingerprint);
    if allowed {
        settings.trusted_networks.push(fingerprint.clone());
    }
    settings.network_permissions.push(NetworkPermission {
        fingerprint,
        interface_id: interface.id.clone(),
        adapter_name: interface.name.clone(),
        ssid: interface.ssid.clone(),
        allowed,
    });
    settings.validate()?;
    Ok(())
}

pub fn resolve_account(
    settings: &Settings,
    interface: Option<&NetworkInterface>,
) -> Result<Option<String>, AppError> {
    resolve_account_with_fallback(settings, interface, settings.selected_account.as_ref())
}

pub fn traffic_network_restricted(s: &Snapshot) -> bool {
    let interface = active_interface(s);
    uses_system_authentication(s)
        || ignored_network(&s.settings, interface)
        || !matches!(
            resolve_account_with_fallback(&s.settings, interface, None),
            Ok(None)
        )
}

fn resolve_account_with_fallback(
    settings: &Settings,
    interface: Option<&NetworkInterface>,
    fallback: Option<&String>,
) -> Result<Option<String>, AppError> {
    let mut matching = settings
        .rules
        .iter()
        .filter(|rule| {
            rule.interface_id
                .as_ref()
                .is_none_or(|id| interface.is_some_and(|i| &i.id == id))
                && rule
                    .ssid
                    .as_ref()
                    .is_none_or(|ssid| interface.is_some_and(|i| i.ssid.as_ref() == Some(ssid)))
                && rule
                    .gateway
                    .is_none_or(|gw| interface.is_some_and(|i| i.gateway == Some(gw)))
        })
        .collect::<Vec<_>>();
    matching.sort_by_key(|r| std::cmp::Reverse(r.priority));
    if let Some(first) = matching.first() {
        let top = matching
            .iter()
            .take_while(|r| r.priority == first.priority)
            .collect::<Vec<_>>();
        if top.iter().any(|r| r.ignore) {
            return Ok(None);
        }
        if top.iter().any(|r| r.account_id != first.account_id) {
            return Err(AppError::new(
                ErrorCode::InvalidInput,
                "存在相同优先级的冲突网络规则，请修改或手动选择账号",
            ));
        }
        if first.account_id.is_some() {
            return Ok(first.account_id.clone());
        }
    }
    Ok(fallback.cloned())
}

fn ignored_network(settings: &Settings, interface: Option<&NetworkInterface>) -> bool {
    let matching = settings
        .rules
        .iter()
        .filter(|r| {
            r.interface_id
                .as_ref()
                .is_none_or(|id| interface.is_some_and(|i| &i.id == id))
                && r.ssid
                    .as_ref()
                    .is_none_or(|s| interface.is_some_and(|i| i.ssid.as_ref() == Some(s)))
                && r.gateway
                    .is_none_or(|g| interface.is_some_and(|i| i.gateway == Some(g)))
        })
        .collect::<Vec<_>>();
    let Some(priority) = matching.iter().map(|r| r.priority).max() else {
        return false;
    };
    matching.iter().any(|r| r.priority == priority && r.ignore)
}

// Cancel only read-only I/O. In particular, check(true) may progress from
// reading gateway status to logging in, and credential changes need cleanup.
async fn read_until_stop<T>(
    read: impl std::future::Future<Output = T>,
    stopped: impl std::future::Future<Output = ()>,
) -> Result<T, AppError> {
    tokio::select! {
        biased;
        _ = stopped => Err(AppError::new(ErrorCode::Cancelled, "后台正在停止")),
        value = read => Ok(value),
    }
}

pub async fn run(scope: Scope, simulation: bool) -> Result<(), AppError> {
    if scope == Scope::System && !crate::maintenance::system_service_supported() {
        return Err(AppError::new(
            ErrorCode::Unavailable,
            "BitNet Lite 不提供系统后台",
        ));
    }
    let paths = bitnet_platform::paths(scope)?;
    let _instance = InstanceLock::acquire(&paths.data_dir)?;
    #[cfg(windows)]
    service_phase("runtime_enter");
    let (tx, mut requests) = mpsc::channel::<Envelope>(24);
    let (publish, state) = watch::channel(Snapshot::new(scope));
    let mut engine = Engine::open(scope, simulation, publish)?;
    let strict_service_startup = cfg!(target_os = "linux") && scope == Scope::System && !simulation;
    if strict_service_startup && engine.snapshot.state == EngineState::CredentialsUnavailable {
        #[cfg(target_os = "linux")]
        let _ = bitnet_platform::service::notify_credentials_unavailable();
        return Err(engine.snapshot.last_error.take().unwrap_or_else(|| {
            AppError::new(
                ErrorCode::CredentialsUnavailable,
                "System credentials are unavailable",
            )
        }));
    }
    let mut changes = bitnet_platform::network::subscribe_changes()?;
    if changes.polling_only {
        engine
            .snapshot
            .capabilities
            .push("network_polling_only".into());
        engine.event(
            "network_monitor_fallback",
            "原生网络通知不可用，已使用有界周期检查",
            None,
            None,
        );
    } else {
        engine.network_changes = Some(changes.receiver.clone());
        engine
            .snapshot
            .capabilities
            .push("native_network_events".into());
    }
    engine.emit();
    let reader = engine
        .history
        .as_ref()
        .and_then(|_| History::open_reader(&paths.history_file).ok());
    let ipc = if strict_service_startup {
        let (listening_tx, listening_rx) = tokio::sync::oneshot::channel();
        let ipc = tokio::spawn(crate::ipc::serve_engine(
            scope,
            tx,
            state,
            reader,
            Some(listening_tx),
        ));
        if listening_rx.await.is_err() {
            ipc.await.map_err(|_| {
                AppError::new(ErrorCode::Unavailable, "System IPC failed to start")
            })??;
            return Err(AppError::new(
                ErrorCode::Unavailable,
                "System IPC did not start",
            ));
        }
        ipc
    } else {
        tokio::spawn(crate::ipc::serve_engine(scope, tx, state, reader, None))
    };
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    if let (true, Err(error)) = (
        strict_service_startup,
        bitnet_platform::service::notify_ready(),
    ) {
        ipc.abort();
        return Err(error);
    }
    let mut next_setup_accept = if !simulation
        && !changes.polling_only
        && matches!(engine.vault, Some(Vault::Real(_)))
        && engine.snapshot.state != EngineState::CredentialsUnavailable
    {
        match persistence::has_setup_settings_backup(&paths.config_file, APP_VERSION) {
            Ok(pending) => pending.then(Instant::now),
            Err(error) => {
                tracing::warn!(code = ?error.code, "cannot read setup settings backup");
                None
            }
        }
    } else {
        None
    };
    let mut network_events_open = true;
    let mut last_tick = now_secs();
    let mut next_prune = now_secs() + 3600;
    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    let service_stop = service::stopped();
    tokio::pin!(service_stop);
    // Check the latch before every iteration while keeping select! fair
    // between commands, periodic work and network events.
    while !service::is_stopping() {
        tokio::select! {
            _ = &mut service_stop => break,
            envelope=requests.recv()=>{
                if service::is_stopping() { break; }
                let Some(envelope)=envelope else{break};
                let request_id=envelope.request.request_id;
                let verification=matches!(&envelope.request.command,Command::VerifyAccount{..}|Command::SwitchAccount{..}|Command::LogoutAndDeleteAccount{..});
                let fresh_credentials=verification || matches!(&envelope.request.command,Command::LoginOnce{..});
                if fresh_credentials {
                    if envelope.answer.is_closed() {
                        continue;
                    }
                    if envelope.queued_at.elapsed() > Duration::from_secs(3) {
                        let result = Err(AppError::new(ErrorCode::Busy, "认证后台正忙，本次操作尚未开始，请重试"));
                        let _ = envelope.answer.send(Reply { api_version: API_VERSION, request_id, result });
                        continue;
                    }
                }
                let network_command=matches!(&envelope.request.command,Command::Check|Command::ProbeIpv6|Command::Login{..}|Command::LoginOnce{..}|Command::Logout{..}|Command::EnableAutomatic{..}|Command::SetNetworkPermission{..});
                let mut event=changes.receiver.clone();event.borrow_and_update();
                let result=if network_command&&network_events_open&&!simulation{
                    let ipv6_only = matches!(&envelope.request.command, Command::ProbeIpv6);
                    tokio::select!{result=engine.execute(envelope.request.command,&envelope.caller)=>result,_=event.changed()=>{if !ipv6_only { engine.next_check=now_secs()+2; } Err(AppError::new(ErrorCode::Cancelled,"网络已变化，旧操作已取消；请先查看当前状态"))}}
                }else{engine.execute(envelope.request.command,&envelope.caller).await};
                if let Err(ref e)=result{if !verification && matches!(e.code,ErrorCode::Network|ErrorCode::GatewayUnavailable|ErrorCode::Credentials|ErrorCode::CredentialsUnavailable){engine.set_error(e.clone());engine.emit();}}
                let _=envelope.answer.send(Reply{api_version:API_VERSION,request_id,result});
                if engine.stopping{let _=tokio::time::timeout(Duration::from_secs(2),envelope.response_written).await;}
            },
            changed=changes.receiver.changed(),if network_events_open=>{
                if changed.is_ok(){
                    engine.cancel_health_check();
                    engine.next_check=now_secs()+2;
                    engine.next_health=now_secs()+3;
                }else{network_events_open=false;}
            },
            _=tick.tick()=>{
                if service::is_stopping(){break;}
                let current=now_secs();
                if current.saturating_sub(last_tick)>5 || current<last_tick {
                    engine.next_check=0;engine.next_health=0;engine.stable_checks=0;
                    let mut details=engine.event_context("info");
                    details["previous_tick_at"]=serde_json::json!(last_tick);
                    details["current_tick_at"]=serde_json::json!(current);
                    details["tick_gap_seconds"]=serde_json::json!(i128::from(current)-i128::from(last_tick));
                    engine.write_event("info","resume_check","检查循环出现时间间隔，重新检查网络",None,None,&details);
                }
                last_tick=current;
                if engine.next_check<=now_secs(){
                    let mut event=changes.receiver.clone();event.borrow_and_update();
                    let result=engine.periodic_check((network_events_open && !simulation).then_some(&mut event)).await;
                    if service::is_stopping() { break; }
                    if let Err(e)=result{engine.set_error(e);engine.emit();}
                }
                let now = Instant::now();
                if engine.ipv6_observe_until.is_some_and(|until| now < until) {
                    engine.sample_connection_ipv6(now);
                }
                if engine.next_health <= now_secs() && engine.health_job.is_none() {
                    engine.start_health_check();
                }
                if network_events_open
                    && changes.receiver.has_changed().is_ok()
                    && next_setup_accept.is_some_and(|due| now >= due)
                {
                    let result = tokio::select! {
                        biased;
                        _ = &mut service_stop => break,
                        result = accept_installed_settings(&paths.config_file, scope, engine.vault.is_some() && engine.history.is_some()) => result,
                    };
                    next_setup_accept = match result {
                        Ok(true) => None,
                        Ok(false) => Some(now + Duration::from_secs(5)),
                        Err(error) => {
                            tracing::warn!(code = ?error.code, "cannot accept setup settings backup");
                            Some(now + Duration::from_secs(60))
                        }
                    };
                }
                let _=bitnet_platform::service::notify_watchdog();
                if current>=next_prune{if let Some(h)=&engine.history{let _=h.prune(engine.snapshot.settings.history_retention_days);}prune_logs(&engine.paths.log_dir,engine.snapshot.settings.log_retention_days);next_prune=current+3600;}
            },
            result = async { (&mut engine.health_job.as_mut().expect("health job pending").task).await },
                if engine.health_job.is_some() => {
                let job = engine.health_job.take().expect("health job pending");
                engine.apply_health_result(job.context, result.ok().flatten());
                engine.emit();
            },
            _=&mut shutdown=>break,
        }
        if engine.stopping {
            break;
        }
        if ipc.is_finished() {
            return ipc
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal, "本地通信任务异常退出"))?;
        }
    }
    #[cfg(windows)]
    service_phase("loop_exit");
    ipc.abort();
    engine.cancel_health_check();
    #[cfg(windows)]
    service_phase("cancel_requested");
    engine.close_online_window();
    #[cfg(windows)]
    service_phase("online_closed");
    engine.event("engine_stop", "引擎停止，保持校园认证会话", None, None);
    #[cfg(windows)]
    service_phase("stop_event_written");
    #[cfg(windows)]
    {
        let _ = ipc.await;
        service_phase("ipc_closed");
        drop(changes);
        service_phase("network_watch_dropped");
        drop(engine);
        service_phase("engine_dropped");
    }
    Ok(())
}

async fn accept_installed_settings(
    path: &std::path::Path,
    scope: Scope,
    data_available: bool,
) -> Result<bool, AppError> {
    if !data_available {
        // An authenticated network session can survive an unreadable account
        // store. Keep the settings backup until both data stores can be read.
        return Ok(!persistence::has_setup_settings_backup(path, APP_VERSION)?);
    }
    if !persistence::setup_settings_ready(path, APP_VERSION)? {
        return Ok(!persistence::has_setup_settings_backup(path, APP_VERSION)?);
    }
    let Ok(Ok(reply)) = tokio::time::timeout(
        Duration::from_millis(750),
        crate::ipc::request(scope, Command::Status),
    )
    .await
    else {
        return Ok(false);
    };
    let snapshot = reply.snapshot()?;
    if snapshot.scope != scope
        || snapshot.app_version != APP_VERSION
        || snapshot.state == EngineState::CredentialsUnavailable
    {
        return Ok(false);
    }
    persistence::accept_setup_settings(path, &snapshot.app_version)?;
    Ok(!persistence::has_setup_settings_backup(
        path,
        &snapshot.app_version,
    )?)
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        if let Ok(mut terminate) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            tokio::select! {_ = terminate.recv()=>{}, _ = tokio::signal::ctrl_c()=>{}};
            return;
        }
    }
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}

struct InstanceLock {
    _file: File,
}
impl InstanceLock {
    fn acquire(data_dir: &std::path::Path) -> Result<Self, AppError> {
        std::fs::create_dir_all(data_dir)
            .map_err(|_| AppError::new(ErrorCode::PermissionDenied, "无法创建状态目录"))?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(data_dir.join("engine.lock"))
            .map_err(|_| AppError::new(ErrorCode::PermissionDenied, "无法打开引擎锁"))?;
        file.try_lock_exclusive()
            .map_err(|_| AppError::new(ErrorCode::Busy, "已有认证引擎运行"))?;
        Ok(Self { _file: file })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stop_interrupts_in_flight_reads_and_preempts_ready_work() {
        use std::future::{pending, ready};
        let (send, stop) = tokio::sync::oneshot::channel::<()>();
        let read = read_until_stop(pending::<()>(), async { stop.await.unwrap() });
        tokio::pin!(read);
        tokio::select! {
            biased;
            _ = &mut read => panic!("read completed before stop"),
            _ = ready(()) => send.send(()).unwrap(),
        }
        let result = tokio::time::timeout(Duration::from_secs(1), read)
            .await
            .unwrap();
        assert_eq!(result.unwrap_err().code, ErrorCode::Cancelled);
        assert_eq!(
            read_until_stop(ready(42), ready(()))
                .await
                .unwrap_err()
                .code,
            ErrorCode::Cancelled
        );
        assert_eq!(read_until_stop(ready(42), pending()).await.unwrap(), 42);
    }

    fn isolated(name: &str) -> (Engine, AppPaths) {
        let data_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/runtime-tests")
            .join(format!("{name}-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&data_dir).unwrap();
        let data_dir = std::fs::canonicalize(data_dir).unwrap();
        let paths = AppPaths {
            config_file: data_dir.join("settings.json"),
            credentials_file: data_dir.join("accounts.enc"),
            history_file: data_dir.join("history.sqlite3"),
            log_dir: data_dir.join("logs"),
            data_dir,
        };
        let (tx, _) = watch::channel(Snapshot::new(Scope::User));
        (
            Engine::open_in(Scope::User, true, tx, paths.clone()).unwrap(),
            paths,
        )
    }
    fn owner() -> Caller {
        Caller {
            owner: true,
            administrator: false,
        }
    }

    #[cfg(windows)]
    #[test]
    fn service_timing_survives_engine_drop_and_log_retention() {
        let (engine, paths) = isolated("service-timing");
        drop(engine);
        let details = serde_json::json!({
            "stage": "runtime_drop_end", "since_stop_ms": 18, "thread_cpu_us": 15625,
        });
        let record = service_record(details.clone());
        append_engine_log(&paths.log_dir, &record).unwrap();
        prune_logs(&paths.log_dir, 1);
        let log = std::fs::read_to_string(paths.log_dir.join(ENGINE_LOG_FILES[0])).unwrap();
        let saved: serde_json::Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
        assert_eq!(saved["kind"], "service_timing");
        assert_eq!(saved["message"], "runtime_drop_end");
        assert_eq!(saved["details"], details);
        assert_eq!(saved["at"], saved["at_ms"].as_u64().unwrap() / 1000);
    }

    #[test]
    fn status_ipv6_counts_preferred_global_addresses_on_the_bound_adapter() {
        let mut adapter = NetworkInterface {
            name: "Selected".into(),
            id: "selected".into(),
            index: 3,
            ipv4: vec![],
            gateway: None,
            up: true,
            wireless: false,
            ssid: None,
            virtual_adapter: false,
            alternate_adapter: false,
            dns: vec![],
            dns_config: None,
            ipv6: vec![],
            ipv6_details: vec![],
            ipv4_mode: None,
            ipv6_enabled: Some(true),
            ipv6_config: Default::default(),
            ipv6_maintenance: Default::default(),
        };
        let address = |address: &str, state, temporary| Ipv6AddressInfo {
            state,
            temporary,
            ..Ipv6AddressInfo::unknown(address.parse().unwrap())
        };
        adapter.ipv6_details = vec![
            address("2001:da8::1", Ipv6AddressState::Preferred, false),
            address("2001:da8::3", Ipv6AddressState::Deprecated, false),
            address("fe80::1", Ipv6AddressState::Preferred, true),
            Ipv6AddressInfo {
                prefix_origin: Ipv6Origin::Manual,
                ..address("fc00::1", Ipv6AddressState::Preferred, true)
            },
        ];
        let info = connection_ipv6(Some(&adapter));
        assert_eq!(info.status, LocalIpv6Status::Normal);
        assert_eq!(info.addresses.len(), 2);
        adapter
            .ipv6_details
            .push(address("2001:da8::2", Ipv6AddressState::Preferred, true));
        let info = connection_ipv6(Some(&adapter));
        assert_eq!(info.status, LocalIpv6Status::Normal);
        assert_eq!(info.addresses[0].address.to_string(), "2001:da8::2");
        for info in &mut adapter.ipv6_details {
            if is_public_ipv6(info.address) {
                info.state = Ipv6AddressState::Deprecated;
            }
        }
        assert_eq!(
            connection_ipv6(Some(&adapter)).status,
            LocalIpv6Status::Pending
        );
        adapter.ipv6_details.push(Ipv6AddressInfo {
            prefix_origin: Ipv6Origin::Manual,
            ..address("fd00::1", Ipv6AddressState::Preferred, false)
        });
        let info = connection_ipv6(Some(&adapter));
        assert_eq!(info.status, LocalIpv6Status::Normal);
        assert_eq!(info.addresses.len(), 3, "ULA stays out of the address list");
        adapter.ipv6_details.push(Ipv6AddressInfo {
            prefix_origin: Ipv6Origin::Manual,
            ..address("fd00::2", Ipv6AddressState::Preferred, false)
        });
        assert_eq!(
            connection_ipv6(Some(&adapter)).status,
            LocalIpv6Status::Pending
        );
        adapter.ipv6_enabled = Some(false);
        assert_eq!(
            connection_ipv6(Some(&adapter)).status,
            LocalIpv6Status::Disabled
        );
    }

    #[tokio::test]
    async fn ipv6_view_checks_are_throttled_and_old_jobs_are_replaced() {
        let (mut engine, _) = isolated("ipv6-view-throttle");
        let begin = Command::ObserveIpv6 {
            check_external: true,
        };
        engine.last_health_finished = Some(Instant::now());
        engine.execute(begin.clone(), &owner()).await.unwrap();
        assert!(engine.health_job.is_none());
        engine.last_health_finished = Some(Instant::now() - Duration::from_secs(10));
        engine.execute(begin.clone(), &owner()).await.unwrap();
        let first = engine.health_job.as_ref().unwrap().task.id();
        engine.execute(begin, &owner()).await.unwrap();
        let second = engine.health_job.take().unwrap();
        assert_ne!(first, second.task.id());
        engine.apply_health_result(second.context, second.task.await.unwrap());
        assert!(engine.next_health > now_secs());
        assert!(engine.last_health_finished.unwrap().elapsed() < Duration::from_secs(10));
    }

    fn traffic_rule() -> TrafficSwitch {
        TrafficSwitch {
            order: ["demo", "b", "c"].into_iter().map(String::from).collect(),
            ..Default::default()
        }
    }

    async fn traffic_fixture(name: &str) -> (Engine, AppPaths) {
        let (mut e, paths) = isolated(name);
        e.snapshot.settings.selected_account = Some("demo".into());
        for id in ["b", "c"] {
            e.execute(
                Command::AccountPut {
                    id: id.into(),
                    username: format!("student-{id}"),
                    password: Secret::new("simulation-only"),
                },
                &owner(),
            )
            .await
            .unwrap();
        }
        e.execute(Command::Resume, &owner()).await.unwrap();
        e.execute(
            Command::SetTrafficSwitch {
                rule: Some(traffic_rule()),
                expected_scope: Scope::User,
                expected_revision: e.snapshot.settings.revision,
            },
            &owner(),
        )
        .await
        .unwrap();
        (e, paths)
    }

    #[tokio::test]
    async fn traffic_only_uses_current_gateway_bytes_and_stops_at_last_account() {
        let (mut e, paths) = traffic_fixture("traffic-order").await;
        let limit = 500_u64 << 30;
        assert_eq!(traffic_rule().limit_bytes(), limit);
        for bytes in [None, Some(0), Some(limit - 1)] {
            e.snapshot.session.bytes_used = Some(u64::MAX);
            e.simulation_session.bytes_used = bytes;
            e.periodic_check(None).await.unwrap();
            assert_eq!(e.snapshot.session.bytes_used, bytes);
            assert_eq!(e.snapshot.session.username.as_deref(), Some("demo"));
        }
        e.simulation_session.bytes_used = Some(limit);
        e.periodic_check(None).await.unwrap();
        assert_eq!(e.snapshot.session.username.as_deref(), Some("student-b"));
        assert_eq!(
            persistence::read_settings(&paths.config_file)
                .unwrap()
                .selected_account
                .as_deref(),
            Some("b")
        );
        e.simulation_session.bytes_used = Some(0);
        e.periodic_check(None).await.unwrap();
        assert_eq!(e.snapshot.session.username.as_deref(), Some("student-b"));
        e.simulation_session.bytes_used = Some(limit + 1);
        e.periodic_check(None).await.unwrap();
        assert_eq!(e.snapshot.session.username.as_deref(), Some("student-c"));
        e.simulation_session.bytes_used = Some(u64::MAX);
        e.periodic_check(None).await.unwrap();
        assert_eq!(e.snapshot.session.bytes_used, Some(u64::MAX));
        assert_eq!(e.snapshot.settings.selected_account.as_deref(), Some("c"));
        assert!(!e.snapshot.verification_hold);
    }

    #[tokio::test]
    async fn traffic_rechecks_before_logout_and_skips_cancelled_samples() {
        let (mut e, _) = traffic_fixture("traffic-recheck").await;
        e.snapshot.session.bytes_used = Some(500_u64 << 30);
        e.simulation_session.bytes_used = Some(0);
        assert_eq!(e.traffic_pair(&e.snapshot.session), Some(("demo", "b")));
        e.check_traffic_switch().await;
        assert_eq!(e.snapshot.session.bytes_used, Some(0));
        assert_eq!(e.snapshot.session.username.as_deref(), Some("demo"));
        e.simulation_session.bytes_used = Some(u64::MAX);
        let (tx, mut rx) = watch::channel(0);
        tx.send(1).unwrap();
        e.periodic_check(Some(&mut rx)).await.unwrap();
        assert_eq!(e.snapshot.session.bytes_used, Some(0));
        assert!(!e.snapshot.verification_hold);
        e.snapshot.session.bytes_used = Some(u64::MAX);
        e.simulation_session.username = Some("external".into());
        e.check_traffic_switch().await;
        assert_eq!(e.simulation_session.username.as_deref(), Some("external"));
        assert_eq!(
            e.snapshot.settings.selected_account.as_deref(),
            Some("demo")
        );
    }

    #[tokio::test]
    async fn traffic_protects_ambiguous_temporary_and_restricted_sessions() {
        let (mut e, _) = traffic_fixture("traffic-guard").await;
        let mut sample = e.simulation_session.clone();
        sample.bytes_used = Some(u64::MAX);
        assert!(e.traffic_pair(&sample).is_some());
        e.temporary_login = Some((network_fingerprint(&e.snapshot).unwrap(), "demo".into()));
        assert!(e.traffic_pair(&sample).is_none());
        e.temporary_login = None;
        e.snapshot.verification_hold = true;
        assert!(e.traffic_pair(&sample).is_none());
        e.snapshot.verification_hold = false;
        e.snapshot.settings.paused = true;
        assert!(e.traffic_pair(&sample).is_none());
        e.snapshot.settings.paused = false;
        e.snapshot.settings.automatic = false;
        assert!(e.traffic_pair(&sample).is_none());
        e.snapshot.settings.automatic = true;
        e.snapshot.network_trusted = false;
        assert!(e.traffic_pair(&sample).is_none());
        e.snapshot.network_trusted = true;
        e.snapshot.settings.rules.push(NetworkRule {
            id: "fixed".into(),
            name: "fixed".into(),
            interface_id: None,
            ssid: None,
            gateway: None,
            account_id: Some("demo".into()),
            ignore: false,
            priority: 1,
        });
        assert!(e.traffic_pair(&sample).is_none());
        e.snapshot.settings.rules.clear();
        sample.auth = AuthState::Unknown;
        assert!(e.traffic_pair(&sample).is_none());
        sample.auth = AuthState::Authenticated;
        e.accounts.push(AccountSecret {
            id: "alias".into(),
            username: "demo".into(),
            password: Secret::new("simulation-only"),
        });
        assert!(e.traffic_pair(&sample).is_none());
        e.accounts.pop();
        sample.username = None;
        assert!(e.traffic_pair(&sample).is_none());
    }

    #[tokio::test]
    async fn traffic_restores_before_skipping_failed_credentials_on_next_sample() {
        let (mut e, _) = traffic_fixture("traffic-fallback").await;
        e.accounts
            .iter_mut()
            .find(|a| a.id == "b")
            .unwrap()
            .password = Secret::new("wrong");
        e.simulation_session.bytes_used = Some(u64::MAX);
        e.periodic_check(None).await.unwrap();
        assert_eq!(e.simulation_session.username.as_deref(), Some("demo"));
        assert_eq!(e.snapshot.settings.blocked_accounts, ["b"]);
        assert!(!e.snapshot.verification_hold);
        e.simulation_session.bytes_used = Some(u64::MAX);
        e.periodic_check(None).await.unwrap();
        assert_eq!(e.simulation_session.username.as_deref(), Some("student-c"));
    }

    #[tokio::test]
    async fn traffic_rule_is_local_revision_checked_and_persistent() {
        let (mut e, paths) = traffic_fixture("traffic-persist").await;
        let saved = || {
            persistence::read_settings(&paths.config_file)
                .unwrap()
                .traffic_switch
        };
        assert_eq!(saved(), Some(traffic_rule()));
        let rev = e.snapshot.settings.revision;
        assert!(e.set_traffic_switch(None, Scope::System, rev).is_err());
        assert!(e.set_traffic_switch(None, Scope::User, rev - 1).is_err());
        for order in [vec!["b"], vec!["b", "b"], vec!["b", "absent"]] {
            let rule = TrafficSwitch {
                order: order.into_iter().map(String::from).collect(),
                ..traffic_rule()
            };
            assert!(e.set_traffic_switch(Some(rule), Scope::User, rev).is_err());
        }
        assert!(e
            .set_traffic_switch(
                Some(TrafficSwitch {
                    limit_gib: 0,
                    ..traffic_rule()
                }),
                Scope::User,
                rev
            )
            .is_err());
        let ReplyData::Settings(portable) =
            e.execute(Command::ExportSettings, &owner()).await.unwrap()
        else {
            panic!()
        };
        assert!(portable.traffic_switch.is_none());
        e.execute(
            Command::SettingsPut {
                settings: *portable,
                expected_revision: rev,
            },
            &owner(),
        )
        .await
        .unwrap();
        assert_eq!(saved(), Some(traffic_rule()));
        e.execute(Command::AccountDelete { id: "c".into() }, &owner())
            .await
            .unwrap();
        assert_eq!(saved().unwrap().order, ["demo", "b"]);
        e.execute(
            Command::AccountPut {
                id: "b".into(),
                username: "different".into(),
                password: Secret::new("simulation-only"),
            },
            &owner(),
        )
        .await
        .unwrap();
        assert_eq!(saved(), None);
        e.set_traffic_switch(
            Some(TrafficSwitch::default()),
            Scope::User,
            e.snapshot.settings.revision,
        )
        .unwrap();
        assert_eq!(saved(), Some(TrafficSwitch::default()));
        drop(e);
        let (tx, _) = watch::channel(Snapshot::new(Scope::User));
        let mut e = Engine::open_in(Scope::User, true, tx, paths.clone()).unwrap();
        assert_eq!(
            e.snapshot.settings.traffic_switch,
            Some(TrafficSwitch::default())
        );
        e.set_traffic_switch(None, Scope::User, e.snapshot.settings.revision)
            .unwrap();
        assert_eq!(saved(), None);
        assert!(!std::fs::read_to_string(&paths.config_file)
            .unwrap()
            .contains("traffic_switch"));
    }

    #[tokio::test]
    async fn traffic_rejects_credential_replacement_if_revocation_cannot_be_saved() {
        let (mut e, paths) = traffic_fixture("traffic-storage").await;
        e.paths.config_file = paths.data_dir.clone();
        let result = e
            .execute(
                Command::AccountPut {
                    id: "b".into(),
                    username: "replacement".into(),
                    password: Secret::new("simulation-only"),
                },
                &owner(),
            )
            .await;
        assert!(result.is_err());
        assert_eq!(e.traffic_account("b").unwrap().username, "student-b");
        assert_eq!(
            persistence::read_settings(&paths.config_file)
                .unwrap()
                .traffic_switch,
            Some(traffic_rule())
        );
    }

    fn logout_and_delete_demo(engine: &Engine) -> Command {
        Command::LogoutAndDeleteAccount {
            id: "demo".into(),
            expected_username: "demo".into(),
            expected_network: network_fingerprint(&engine.snapshot).unwrap(),
            expected_scope: engine.snapshot.scope,
            expected_revision: engine.snapshot.settings.revision,
        }
    }

    #[tokio::test]
    async fn logout_and_delete_only_removes_the_confirmed_account_and_persists_pause() {
        let (mut e, paths) = traffic_fixture("logout-delete").await;
        let revision = e.snapshot.settings.revision;
        let cursor = e.history.as_ref().unwrap().last_insert_id();
        assert!(e
            .snapshot
            .capabilities
            .iter()
            .any(|c| c == "logout_and_delete_account"));
        e.execute(logout_and_delete_demo(&e), &owner())
            .await
            .unwrap();
        assert_eq!(e.simulation_session.auth, AuthState::Unauthenticated);
        assert_eq!(e.snapshot.session.auth, AuthState::Unauthenticated);
        assert_eq!(e.snapshot.state, EngineState::Paused);
        assert!(!e.snapshot.accounts.iter().any(|a| a.id == "demo"));
        assert_eq!(e.accounts.len(), 2);
        let persisted = persistence::read_settings(&paths.config_file).unwrap();
        assert!(persisted.paused);
        // One revision for the pause, one for removal and selection together.
        assert_eq!(persisted.revision, revision + 2);
        assert_eq!(persisted.selected_account, None);
        assert_eq!(persisted.traffic_switch.unwrap().order, ["b", "c"]);
        let events = e.history.as_ref().unwrap().since(cursor).unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "traffic_switch")
                .count(),
            1
        );
        e.periodic_check(None).await.unwrap();
        assert_eq!(e.simulation_session.auth, AuthState::Unauthenticated);
    }

    #[tokio::test]
    async fn logout_and_delete_checks_the_live_gateway_even_with_an_online_snapshot() {
        let (mut e, _) = traffic_fixture("logout-delete-changed").await;
        let before = e.snapshot.settings.clone();
        for (auth, username) in [
            (AuthState::Authenticated, Some("student-b".into())),
            (AuthState::Authenticated, None),
            (AuthState::Unauthenticated, None),
            (AuthState::Unknown, None),
        ] {
            e.simulation_session.auth = auth;
            e.simulation_session.username = username;
            let gateway = e.simulation_session.clone();
            assert_eq!(e.snapshot.session.username.as_deref(), Some("demo"));
            assert!(e
                .execute(logout_and_delete_demo(&e), &owner())
                .await
                .is_err());
            assert_eq!(e.simulation_session, gateway);
            assert_eq!(e.snapshot.settings, before);
            assert_eq!(e.accounts.len(), 3);
        }
        // The original delete-only choice must never target a gateway session.
        e.simulation_session = e.snapshot.session.clone();
        let gateway = e.simulation_session.clone();
        e.execute(Command::AccountDelete { id: "demo".into() }, &owner())
            .await
            .unwrap();
        assert_eq!(e.simulation_session, gateway);
        assert!(!e.snapshot.settings.paused);
        assert_eq!(e.accounts.len(), 2);
    }

    #[tokio::test]
    async fn logout_and_delete_rolls_back_selection_and_traffic_order_on_vault_failure() {
        let (mut e, paths) = traffic_fixture("delete-vault-failure").await;
        let mut expected = e.snapshot.settings.clone();
        let cursor = e.history.as_ref().unwrap().last_insert_id();
        // Reject reopening the vault before touching a real credential store.
        // The settings file remains writable for the staged change and rollback.
        e.vault = None;
        e.paths.data_dir.clear();
        for logout in [false, true] {
            let command = if logout {
                expected.paused = true;
                expected.revision += 1;
                logout_and_delete_demo(&e)
            } else {
                Command::AccountDelete { id: "demo".into() }
            };
            let error = e.execute(command, &owner()).await.unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidInput);
            assert_eq!(e.snapshot.settings, expected);
            assert_eq!(
                persistence::read_settings(&paths.config_file).unwrap(),
                expected
            );
            assert_eq!(e.accounts.len(), 3);
            assert_eq!(e.snapshot.accounts[0].id, "demo");
        }
        assert_eq!(e.simulation_session.auth, AuthState::Unauthenticated);
        let events = e.history.as_ref().unwrap().since(cursor).unwrap();
        assert!(events.iter().any(|event| event.kind == "logout"));
        assert!(!events
            .iter()
            .any(|event| matches!(event.kind.as_str(), "traffic_switch" | "account_deleted")));
    }

    #[tokio::test]
    async fn logout_and_delete_preserves_credentials_if_selection_cannot_be_saved() {
        let (mut e, paths) = isolated("delete-write-failure");
        e.snapshot.settings.selected_account = Some("demo".into());
        e.paths.config_file = paths.data_dir;
        assert!(e.delete_saved_account("demo").is_err());
        assert_eq!(
            e.snapshot.settings.selected_account.as_deref(),
            Some("demo")
        );
        assert_eq!(e.accounts[0].id, "demo");
        assert_eq!(e.snapshot.accounts[0].id, "demo");
    }

    #[tokio::test]
    async fn logout_and_delete_rejects_stale_or_unauthorized_requests_before_logout() {
        let (mut e, paths) = traffic_fixture("logout-delete-stale").await;
        let before = e.snapshot.settings.clone();
        let network = network_fingerprint(&e.snapshot).unwrap();
        let rev = before.revision;
        for (id, username, fingerprint, expected_scope, expected_revision) in [
            ("b", "demo", &network[..], Scope::User, rev),
            ("demo", "student-b", &network[..], Scope::User, rev),
            ("demo", "demo", "stale", Scope::User, rev),
            ("demo", "demo", &network[..], Scope::System, rev),
            ("demo", "demo", &network[..], Scope::User, rev + 1),
        ] {
            let command = Command::LogoutAndDeleteAccount {
                id: id.into(),
                expected_username: username.into(),
                expected_network: fingerprint.into(),
                expected_scope,
                expected_revision,
            };
            assert!(e.execute(command, &owner()).await.is_err());
        }
        let stranger = Caller {
            owner: false,
            administrator: false,
        };
        assert_eq!(
            e.execute(logout_and_delete_demo(&e), &stranger)
                .await
                .unwrap_err()
                .code,
            ErrorCode::PermissionDenied
        );
        // Failing to persist the pause must leave both session and credentials intact.
        e.paths.config_file = paths.data_dir;
        assert!(e
            .execute(logout_and_delete_demo(&e), &owner())
            .await
            .is_err());
        assert_eq!(e.simulation_session.username.as_deref(), Some("demo"));
        assert_eq!(e.snapshot.settings, before);
        assert_eq!(e.accounts.len(), 3);
    }

    fn saved_switch(engine: &Engine, id: &str, confirmed: bool) -> Command {
        Command::SwitchAccount {
            id: id.into(),
            expected_network: network_fingerprint(&engine.snapshot).unwrap(),
            expected_scope: engine.snapshot.scope,
            expected_revision: engine.snapshot.settings.revision,
            confirmed,
        }
    }

    #[tokio::test]
    async fn saved_switch_confirms_replacement_and_commits_selection_after_login() {
        let (mut engine, paths) = isolated("switch-saved");
        engine.snapshot.settings.selected_account = Some("demo".into());
        engine.execute(Command::Resume, &owner()).await.unwrap();
        engine
            .execute(
                Command::AccountPut {
                    id: "other".into(),
                    username: "other-user".into(),
                    password: Secret::new("saved-password"),
                },
                &owner(),
            )
            .await
            .unwrap();
        let before = engine.snapshot.settings.clone();
        let error = engine
            .execute(saved_switch(&engine, "other", false), &owner())
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::ConfirmationRequired);
        assert_eq!(engine.snapshot.settings, before);
        assert_eq!(engine.simulation_session.username.as_deref(), Some("demo"));

        let snapshot = engine
            .execute(saved_switch(&engine, "other", true), &owner())
            .await
            .unwrap()
            .snapshot()
            .unwrap();
        assert_eq!(snapshot.session.username.as_deref(), Some("other-user"));
        assert_eq!(snapshot.settings.selected_account.as_deref(), Some("other"));
        assert_eq!(snapshot.settings.revision, before.revision + 1);
        assert_eq!(snapshot.settings.automatic, before.automatic);
        assert_eq!(snapshot.settings.paused, before.paused);
        assert!(!snapshot.verification_hold);
        assert_eq!(engine.accounts.len(), 2);
        assert_eq!(engine.accounts[1].password.expose(), "saved-password");
        assert_eq!(
            persistence::read_settings(&paths.config_file).unwrap(),
            snapshot.settings
        );
    }

    #[tokio::test]
    async fn rejected_saved_switch_restores_previous_account_and_selection() {
        let (mut engine, paths) = isolated("switch-rejected");
        engine.snapshot.settings.selected_account = Some("demo".into());
        engine.execute(Command::Resume, &owner()).await.unwrap();
        engine
            .execute(
                Command::AccountPut {
                    id: "rejected".into(),
                    username: "rejected-user".into(),
                    password: Secret::new("wrong"),
                },
                &owner(),
            )
            .await
            .unwrap();
        let before = engine.snapshot.settings.clone();
        let error = engine
            .execute(saved_switch(&engine, "rejected", true), &owner())
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Credentials);
        assert!(error.message.contains("已确认原账号在线"));
        assert_eq!(engine.snapshot.settings, before);
        assert_eq!(engine.simulation_session.username.as_deref(), Some("demo"));
        assert!(!engine.snapshot.verification_hold);
        assert_eq!(
            persistence::read_settings(&paths.config_file).unwrap(),
            before
        );
        assert_eq!(engine.accounts.len(), 2);
    }

    #[tokio::test]
    async fn saved_switch_rejects_stale_context_before_changing_the_session() {
        let (mut engine, _) = isolated("switch-stale");
        engine.snapshot.settings.selected_account = Some("demo".into());
        engine.execute(Command::Resume, &owner()).await.unwrap();
        let before = engine.snapshot.settings.clone();
        let fingerprint = network_fingerprint(&engine.snapshot).unwrap();
        for (expected_network, expected_scope, expected_revision) in [
            ("stale".into(), Scope::User, before.revision),
            (fingerprint.clone(), Scope::System, before.revision),
            (fingerprint.clone(), Scope::User, before.revision + 1),
        ] {
            assert!(engine
                .execute(
                    Command::SwitchAccount {
                        id: "demo".into(),
                        expected_network,
                        expected_scope,
                        expected_revision,
                        confirmed: true,
                    },
                    &owner()
                )
                .await
                .is_err());
        }
        let stranger = Caller {
            owner: false,
            administrator: false,
        };
        assert_eq!(
            engine
                .execute(saved_switch(&engine, "demo", true), &stranger)
                .await
                .unwrap_err()
                .code,
            ErrorCode::PermissionDenied
        );
        assert_eq!(engine.simulation_session.username.as_deref(), Some("demo"));
        assert_eq!(engine.snapshot.settings, before);
    }

    #[tokio::test]
    async fn saved_switch_logs_in_from_offline_and_holds_on_selection_save_failure() {
        let (mut engine, paths) = isolated("switch-save-failure");
        engine.check(false).await.unwrap();
        let before = engine.snapshot.settings.clone();
        std::fs::create_dir(&paths.config_file).unwrap();
        let error = engine
            .execute(saved_switch(&engine, "demo", false), &owner())
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Unavailable);
        assert!(error.message.contains("账号已登录"));
        assert_eq!(engine.snapshot.session.username.as_deref(), Some("demo"));
        assert_eq!(engine.snapshot.settings, before);
        assert!(engine.snapshot.verification_hold);
    }

    #[tokio::test]
    async fn clearing_diagnostic_logs_preserves_history_and_other_files() {
        let (mut engine, paths) = isolated("clear-engine-logs");
        let history_before = engine.history.as_ref().unwrap().recent(10).unwrap().len();
        let startup = paths.log_dir.join("startup-error.log");
        let unrelated = paths.log_dir.join("engine.99.jsonl");
        std::fs::write(&startup, b"startup").unwrap();
        std::fs::write(&unrelated, b"unrelated").unwrap();
        for name in ENGINE_LOG_FILES {
            std::fs::write(paths.log_dir.join(name), b"{}\n").unwrap();
        }
        assert!(matches!(
            engine.execute(Command::LogSize, &owner()).await.unwrap(),
            ReplyData::LogSize {
                scope: Scope::User,
                bytes: 15
            }
        ));
        assert_eq!(
            engine
                .execute(
                    Command::ClearLogs {
                        expected_scope: Scope::System
                    },
                    &owner()
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::Busy
        );
        engine.snapshot.scope = Scope::System;
        assert_eq!(
            engine
                .execute(
                    Command::ClearLogs {
                        expected_scope: Scope::System
                    },
                    &owner()
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::PermissionDenied
        );
        engine.snapshot.scope = Scope::User;
        assert!(matches!(
            engine
                .execute(
                    Command::ClearLogs {
                        expected_scope: Scope::User
                    },
                    &owner()
                )
                .await
                .unwrap(),
            ReplyData::LogsCleared {
                scope: Scope::User,
                bytes: 15
            }
        ));
        assert!(matches!(
            engine.execute(Command::LogSize, &owner()).await.unwrap(),
            ReplyData::LogSize {
                scope: Scope::User,
                bytes: 0
            }
        ));
        assert_eq!(std::fs::read(startup).unwrap(), b"startup");
        assert_eq!(std::fs::read(unrelated).unwrap(), b"unrelated");
        assert_eq!(
            engine.history.as_ref().unwrap().recent(10).unwrap().len(),
            history_before
        );
    }

    #[tokio::test]
    async fn log_clear_refuses_non_regular_files_before_deleting_any_logs() {
        let (mut engine, paths) = isolated("non-regular-engine-log");
        let active_log = paths.log_dir.join(ENGINE_LOG_FILES[0]);
        let unexpected_directory = paths.log_dir.join(ENGINE_LOG_FILES[1]);
        std::fs::create_dir(&unexpected_directory).unwrap();
        let error = engine
            .execute(
                Command::ClearLogs {
                    expected_scope: Scope::User,
                },
                &owner(),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Unavailable);
        assert!(active_log.is_file());
        assert!(unexpected_directory.is_dir());
    }

    #[tokio::test]
    async fn one_time_login_keeps_settings_and_cannot_replace_an_online_session() {
        let (mut engine, _) = isolated("one-time-login");
        engine.check(false).await.unwrap();
        let before = engine.snapshot.settings.clone();
        let count = engine.accounts.len();
        let expected_network = network_fingerprint(&engine.snapshot).unwrap();
        let command = |username: &str| Command::LoginOnce {
            username: username.into(),
            password: Secret::new("synthetic"),
            expected_network: expected_network.clone(),
        };
        engine.execute(command("once"), &owner()).await.unwrap();
        assert_eq!(engine.snapshot.session.username.as_deref(), Some("once"));
        let error = engine
            .execute(command("second"), &owner())
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::ConfirmationRequired);
        assert_eq!(engine.snapshot.session.username.as_deref(), Some("once"));
        assert_eq!(engine.snapshot.settings, before);
        assert_eq!(engine.accounts.len(), count);
    }

    #[tokio::test]
    async fn one_time_login_checks_network_and_credentials_without_requiring_a_vault() {
        let (mut engine, _) = isolated("one-time-no-vault");
        engine.check(false).await.unwrap();
        engine.vault = None;
        let before = engine.snapshot.settings.clone();
        let expected_network = network_fingerprint(&engine.snapshot).unwrap();
        let login = |expected_network: String, password: &str| Command::LoginOnce {
            username: "fixture".into(),
            password: Secret::new(password),
            expected_network,
        };
        let changed = engine
            .execute(login("previous-network".into(), "synthetic"), &owner())
            .await
            .unwrap_err();
        assert_eq!(changed.code, verification_network_changed().code);
        let rejected = engine
            .execute(login(expected_network.clone(), "wrong"), &owner())
            .await
            .unwrap_err();
        assert_eq!(rejected.code, ErrorCode::Credentials);
        assert_eq!(engine.snapshot.session.auth, AuthState::Unauthenticated);
        engine
            .execute(login(expected_network, "synthetic"), &owner())
            .await
            .unwrap();
        assert_eq!(engine.snapshot.session.username.as_deref(), Some("fixture"));
        assert_eq!(engine.snapshot.settings, before);
        assert!(engine.vault.is_none());
    }

    #[tokio::test]
    async fn offline_verification_preserves_a_session_started_after_the_form_was_shown() {
        let (mut engine, _) = isolated("verify-offline-race");
        engine.check(false).await.unwrap();
        assert_eq!(engine.snapshot.session.auth, AuthState::Unauthenticated);
        let settings = engine.snapshot.settings.clone();
        let accounts = engine.accounts.len();
        let verify = Command::VerifyAccount {
            id: "new".into(),
            username: "new-user".into(),
            password: Secret::new("good"),
            expected_network: network_fingerprint(&engine.snapshot).unwrap(),
            allow_sign_out: false,
        };
        for username in ["other-user", "new-user"] {
            let active = GatewaySession {
                auth: AuthState::Authenticated,
                username: Some(username.into()),
                online_seconds: Some(1234),
                ..GatewaySession::default()
            };
            engine.simulation_session = active.clone();
            let error = engine.execute(verify.clone(), &owner()).await.unwrap_err();
            assert_eq!(error.code, ErrorCode::ConfirmationRequired);
            assert!(error.message.contains("刷新"));
            assert_eq!(engine.simulation_session, active);
            assert_eq!(engine.snapshot.session, active);
            assert!(!engine.snapshot.verification_hold);
            assert_eq!(engine.snapshot.settings, settings);
            assert_eq!(engine.accounts.len(), accounts);
        }
        engine.simulation_session = GatewaySession {
            auth: AuthState::Unauthenticated,
            ..GatewaySession::default()
        };
        engine.execute(verify, &owner()).await.unwrap();
        assert_eq!(
            engine.snapshot.settings.selected_account.as_deref(),
            Some("new")
        );
        assert_eq!(engine.accounts.len(), accounts + 1);
    }

    #[tokio::test]
    async fn account_verification_saves_only_after_a_fresh_login() {
        let (mut engine, paths) = isolated("verify-account");
        engine
            .execute(Command::AccountSelect { id: "demo".into() }, &owner())
            .await
            .unwrap();
        engine.execute(Command::Resume, &owner()).await.unwrap();
        let before = engine.snapshot.settings.clone();
        let fingerprint = network_fingerprint(&engine.snapshot).unwrap();
        let verify = |password: &str, expected_network: String| Command::VerifyAccount {
            id: "new".into(),
            username: "new-user".into(),
            password: Secret::new(password),
            expected_network,
            allow_sign_out: true,
        };

        let stale = engine
            .execute(verify("good", "stale".into()), &owner())
            .await
            .unwrap_err();
        assert_eq!(stale.code, ErrorCode::Cancelled);
        assert_eq!(engine.simulation_session.username.as_deref(), Some("demo"));
        let bad = engine
            .execute(verify("wrong", fingerprint.clone()), &owner())
            .await
            .unwrap_err();
        assert_eq!(bad.code, ErrorCode::Credentials);
        assert!(bad.message.contains("已确认原账号在线"));
        assert_eq!(engine.simulation_session.username.as_deref(), Some("demo"));
        assert_eq!(engine.accounts.len(), 1);
        assert_eq!(engine.snapshot.settings, before);
        assert_eq!(
            persistence::read_settings(&paths.config_file).unwrap(),
            before
        );

        let good = engine
            .execute(verify("good", fingerprint), &owner())
            .await
            .unwrap()
            .snapshot()
            .unwrap();
        assert_eq!(good.settings.selected_account.as_deref(), Some("new"));
        assert_eq!(good.session.username.as_deref(), Some("new-user"));
        assert_eq!(good.accounts.len(), 2);
        assert_eq!(good.settings.revision, before.revision + 1);
        assert_eq!(
            persistence::read_settings(&paths.config_file).unwrap(),
            good.settings
        );
    }

    #[tokio::test]
    async fn failed_account_verification_does_not_guess_a_restore_account() {
        let (mut engine, _) = isolated("verify-unknown-session");
        engine.snapshot.settings.automatic = true;
        engine.snapshot.settings.selected_account = Some("demo".into());
        engine.simulation_session.auth = AuthState::Authenticated;
        engine.simulation_session.username = Some("external".into());
        engine.check(false).await.unwrap();
        let expected_network = network_fingerprint(&engine.snapshot).unwrap();
        let previous_settings = engine.snapshot.settings.clone();
        let result = engine
            .execute(
                Command::VerifyAccount {
                    id: "candidate".into(),
                    username: "candidate".into(),
                    password: Secret::new("wrong"),
                    expected_network,
                    allow_sign_out: true,
                },
                &owner(),
            )
            .await
            .unwrap_err();
        assert!(result.message.contains("自动认证已暂停"));
        assert!(engine.snapshot.verification_hold);
        assert_eq!(engine.snapshot.settings, previous_settings);
        engine.check(true).await.unwrap();
        assert_eq!(engine.simulation_session.auth, AuthState::Unauthenticated);
    }
    #[test]
    fn conflicts_never_choose_an_arbitrary_account() {
        let mut s = Settings::default();
        for (id, account) in [("a", "one"), ("b", "two")] {
            s.rules.push(NetworkRule {
                id: id.into(),
                name: id.into(),
                interface_id: None,
                ssid: None,
                gateway: None,
                account_id: Some(account.into()),
                ignore: false,
                priority: 1,
            });
        }
        assert!(resolve_account(&s, None).is_err());
    }
    #[test]
    fn ignore_rule_wins_ties() {
        let mut s = Settings {
            selected_account: Some("one".into()),
            ..Default::default()
        };
        s.rules.push(NetworkRule {
            id: "ignore".into(),
            name: "ignore".into(),
            interface_id: None,
            ssid: None,
            gateway: None,
            account_id: None,
            ignore: true,
            priority: 1,
        });
        assert_eq!(resolve_account(&s, None).unwrap(), None);
    }

    #[tokio::test]
    async fn manual_check_updates_health_even_before_the_periodic_deadline() {
        let (mut engine, _) = isolated("manual-health-check");
        engine
            .execute(Command::AccountSelect { id: "demo".into() }, &owner())
            .await
            .unwrap();
        engine.execute(Command::Resume, &owner()).await.unwrap();
        engine.snapshot.health = HealthStatus::default();
        engine.next_health = now_secs() + 300;
        engine.observe_online();
        assert_eq!(engine.next_health, 0);
        engine.next_health = now_secs() + 300;
        let snapshot = engine
            .execute(Command::Check, &owner())
            .await
            .unwrap()
            .snapshot()
            .unwrap();
        assert!(snapshot.health.checked_at.is_some());
        assert_eq!(snapshot.health.internet, Health::Healthy);
    }

    #[tokio::test]
    async fn manual_check_of_ignored_network_does_not_report_an_old_session() {
        let (mut engine, _) = isolated("ignored-check");
        engine
            .execute(Command::AccountSelect { id: "demo".into() }, &owner())
            .await
            .unwrap();
        engine.execute(Command::Resume, &owner()).await.unwrap();
        assert_eq!(engine.snapshot.session.auth, AuthState::Authenticated);
        engine.health_check().await;

        let mut settings = engine.snapshot.settings.clone();
        settings.rules.push(NetworkRule {
            id: "ignore".into(),
            name: "Ignore simulation".into(),
            interface_id: Some("simulation".into()),
            ssid: None,
            gateway: None,
            account_id: None,
            ignore: true,
            priority: 1,
        });
        engine
            .execute(
                Command::SettingsPut {
                    expected_revision: settings.revision,
                    settings,
                },
                &owner(),
            )
            .await
            .unwrap();
        let snapshot = engine
            .execute(Command::Check, &owner())
            .await
            .unwrap()
            .snapshot()
            .unwrap();
        assert_eq!(snapshot.environment, Environment::NonCampus);
        assert!(snapshot.active_binding.is_some());
        assert_eq!(snapshot.session.auth, AuthState::Unknown);
        assert_eq!(snapshot.health, HealthStatus::default());
        assert!(engine.online_window.is_none());
        assert_eq!(engine.simulation_session.auth, AuthState::Authenticated);

        engine.health_check().await;
        assert_eq!(engine.snapshot.health, HealthStatus::default());

        let login = engine
            .execute(
                Command::Login {
                    account_id: None,
                    force: false,
                    confirmed: false,
                },
                &owner(),
            )
            .await
            .unwrap()
            .snapshot()
            .unwrap();
        assert_eq!(login.session.auth, AuthState::Authenticated);
    }

    #[tokio::test]
    async fn manual_logout_pause_survives_restart() {
        let (mut engine, paths) = isolated("logout");
        engine
            .execute(Command::AccountSelect { id: "demo".into() }, &owner())
            .await
            .unwrap();
        engine.execute(Command::Resume, &owner()).await.unwrap();
        assert_eq!(engine.snapshot.session.auth, AuthState::Authenticated);
        assert!(engine
            .execute(Command::Logout { confirmed: false }, &owner())
            .await
            .is_err());
        assert!(!engine.snapshot.settings.paused);
        engine
            .execute(Command::Logout { confirmed: true }, &owner())
            .await
            .unwrap();
        assert!(engine.snapshot.settings.paused);
        drop(engine);
        let (tx, _) = watch::channel(Snapshot::new(Scope::User));
        let mut restarted = Engine::open_in(Scope::User, true, tx, paths).unwrap();
        restarted.check(true).await.unwrap();
        assert_eq!(restarted.snapshot.state, EngineState::Paused);
        assert_eq!(restarted.snapshot.session.auth, AuthState::Unauthenticated);
        assert_eq!(
            restarted
                .history
                .as_ref()
                .unwrap()
                .statistics()
                .unwrap()
                .login_successes,
            1
        );
    }
    #[tokio::test]
    async fn credential_rejection_blocks_only_until_replaced() {
        let (mut engine, _) = isolated("credentials");
        engine
            .execute(
                Command::AccountPut {
                    id: "campus".into(),
                    username: "test-user".into(),
                    password: Secret::new("wrong"),
                },
                &owner(),
            )
            .await
            .unwrap();
        let mut settings = engine.snapshot.settings.clone();
        settings.automatic = true;
        let revision = settings.revision;
        engine
            .execute(
                Command::SettingsPut {
                    settings,
                    expected_revision: revision,
                },
                &owner(),
            )
            .await
            .unwrap();
        let error = engine.check(true).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::Credentials);
        engine.set_error(error);
        for _ in 0..3 {
            engine.check(true).await.unwrap();
        }
        assert_eq!(
            engine
                .history
                .as_ref()
                .unwrap()
                .statistics()
                .unwrap()
                .login_failures,
            1
        );
        assert!(persistence::read_settings(&engine.paths.config_file)
            .unwrap()
            .blocked_accounts
            .contains(&"campus".into()));
        engine
            .execute(
                Command::AccountPut {
                    id: "campus".into(),
                    username: "test-user".into(),
                    password: Secret::new("new-synthetic-secret"),
                },
                &owner(),
            )
            .await
            .unwrap();
        engine.check(true).await.unwrap();
        assert_eq!(engine.snapshot.session.auth, AuthState::Authenticated);
        let snapshot = serde_json::to_string(&engine.snapshot).unwrap();
        assert!(!snapshot.contains("new-synthetic-secret"));
        assert!(
            !std::fs::read_to_string(engine.paths.log_dir.join("engine.jsonl"))
                .unwrap()
                .contains("new-synthetic-secret")
        );
    }
    #[tokio::test]
    async fn stale_settings_cannot_overwrite_manual_pause() {
        let (mut engine, _) = isolated("revision");
        let stale = engine.snapshot.settings.clone();
        engine.execute(Command::Pause, &owner()).await.unwrap();
        let error = engine
            .execute(
                Command::SettingsPut {
                    expected_revision: stale.revision,
                    settings: stale,
                },
                &owner(),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Busy);
        assert!(engine.snapshot.settings.paused);
    }
    #[test]
    fn degraded_event_has_bounded_redacted_evidence_and_recovers_without_reauth() {
        let (mut engine, _) = isolated("probe-evidence");
        engine.simulation = false;
        engine.snapshot.session.auth = AuthState::Authenticated;
        engine.snapshot.environment = Environment::Campus;
        engine.snapshot.settings.language = "zh-CN".into();
        engine.snapshot.settings.health_targets.resize(
            MAX_HEALTH_TARGETS,
            "https://private.test/token-secret".into(),
        );
        let mut health = HealthStatus {
            internet: Health::Degraded,
            checked_at: Some(123),
            ipv6_status: Ipv6Status::Normal,
            public_ipv6: Some("2001:db8::5".parse().unwrap()),
            dns_probe: Some(DnsProbeObservation {
                host: "private.test".into(),
                result: DnsProbeResult::Ok,
                addresses: 1,
                resolved_addresses: vec!["192.0.2.10".parse().unwrap()],
                elapsed_ms: 4,
            }),
            ..Default::default()
        };
        health.health_probes = (1..=MAX_HEALTH_TARGETS)
            .map(|target| HealthProbeObservation {
                target,
                expect: HealthProbeExpectation::Status(204),
                outcome: ProbeOutcome::UnexpectedStatus,
                status: Some(302),
                body_match: None,
                used_ipv6: Some(false),
                on_selected_interface: Some(true),
                elapsed_ms: 23,
            })
            .collect();
        health.health_probes[0].outcome = ProbeOutcome::Timeout;
        health.health_probes[0].status = None;
        health.health_probes[0].elapsed_ms = 5000;
        let context = HealthContext::from(&engine.snapshot);
        engine.apply_health_result(context, Some(health));
        let events = engine.history.as_ref().unwrap().recent(1).unwrap();
        let entry = &events[0];
        assert_eq!(entry.kind, "health_degraded");
        assert!(entry.message.contains("Microsoft 超时 (5000 ms)"));
        assert!(
            entry.message.contains("Google 返回 HTTP 302") && entry.message.contains("预期 204")
        );
        assert!(entry.message.contains("DNS 正常") && entry.message.contains("IPv6 可用"));
        let details = entry.details.as_ref().unwrap();
        assert_eq!(details["level"], "warning");
        assert_eq!(details["schema_version"], 2);
        assert_eq!(details["scope"], "user");
        assert_eq!(details["engine_pid"], std::process::id());
        assert_eq!(details["health"]["checked_at"], 123);
        assert_eq!(details["health"]["probes"][0]["outcome"], "timeout");
        assert_eq!(details["health"]["probes"][1]["status"], 302);
        assert_eq!(details["health"]["dns"]["elapsed_ms"], 4);
        let encoded = serde_json::to_string(entry).unwrap();
        for private in ["private.test", "token-secret", "192.0.2.10", "2001:db8"] {
            assert!(!encoded.contains(private));
        }
        assert!(encoded.len() * 40 + 512 < crate::ipc::MAX_FRAME);
        assert_eq!(engine.snapshot.state, EngineState::NetworkDegraded);
        engine.apply_health_result(
            context,
            Some(HealthStatus {
                internet: Health::Healthy,
                ..Default::default()
            }),
        );
        assert_eq!(engine.snapshot.state, EngineState::Online);
        assert_eq!(engine.snapshot.session.auth, AuthState::Authenticated);
        let events = engine.history.as_ref().unwrap().recent(1).unwrap();
        assert_eq!(events[0].kind, "health_recovered");
    }

    #[tokio::test]
    async fn degraded_internet_preserves_authenticated_session() {
        let (mut engine, _) = isolated("degraded");
        engine
            .execute(Command::AccountSelect { id: "demo".into() }, &owner())
            .await
            .unwrap();
        engine.execute(Command::Resume, &owner()).await.unwrap();
        engine.snapshot.health.internet = Health::Degraded;
        engine.check(true).await.unwrap();
        assert_eq!(engine.snapshot.session.auth, AuthState::Authenticated);
        assert_eq!(engine.snapshot.state, EngineState::NetworkDegraded);
        assert_eq!(
            engine
                .history
                .as_ref()
                .unwrap()
                .statistics()
                .unwrap()
                .login_successes,
            1
        );
    }
    #[tokio::test]
    async fn unknown_gateway_state_never_triggers_login() {
        let (mut engine, _) = isolated("unknown");
        engine.snapshot.settings.automatic = true;
        engine.snapshot.settings.selected_account = Some("demo".into());
        engine.simulation_session.auth = AuthState::Unknown;
        engine.check(true).await.unwrap();
        assert_eq!(engine.snapshot.session.auth, AuthState::Unknown);
        assert_eq!(
            engine
                .history
                .as_ref()
                .unwrap()
                .statistics()
                .unwrap()
                .login_successes,
            0
        );
    }
    #[tokio::test]
    async fn an_unapproved_network_never_receives_automatic_credentials() {
        let (mut engine, _) = isolated("unapproved");
        engine.snapshot.settings.automatic = true;
        engine.snapshot.settings.selected_account = Some("demo".into());
        engine.snapshot.session.auth = AuthState::Unauthenticated;
        engine.snapshot.network_trusted = false;
        engine.reconcile_auth(true).await.unwrap();
        assert_eq!(engine.snapshot.session.auth, AuthState::Unauthenticated);
        assert_eq!(
            engine.snapshot.last_error.as_ref().unwrap().code,
            ErrorCode::ConfirmationRequired
        );
        assert_eq!(
            engine
                .history
                .as_ref()
                .unwrap()
                .statistics()
                .unwrap()
                .login_successes,
            0
        );
        engine.snapshot.network_trusted = true;
        engine.reconcile_auth(true).await.unwrap();
        assert_eq!(engine.snapshot.session.auth, AuthState::Authenticated);
    }
    #[tokio::test]
    async fn imported_settings_cannot_grant_network_trust() {
        let (mut engine, _) = isolated("trust-import");
        let mut settings = engine.snapshot.settings.clone();
        settings.trusted_networks.push("a".repeat(64));
        let revision = settings.revision;
        engine
            .execute(
                Command::SettingsPut {
                    settings,
                    expected_revision: revision,
                },
                &owner(),
            )
            .await
            .unwrap();
        assert!(engine.snapshot.settings.trusted_networks.is_empty());
        engine
            .execute(Command::TrustNetwork { trusted: true }, &owner())
            .await
            .unwrap();
        assert_eq!(
            persistence::read_settings(&engine.paths.config_file)
                .unwrap()
                .trusted_networks
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn approval_is_bound_to_the_displayed_network_and_decline_survives_checks() {
        let (mut engine, _) = isolated("network-decision");
        engine.snapshot.settings.automatic = true;
        engine.snapshot.settings.selected_account = Some("demo".into());
        engine.check(false).await.unwrap();
        let fingerprint = network_fingerprint(&engine.snapshot).unwrap();

        let stale = engine
            .execute(
                Command::SetNetworkPermission {
                    expected_network: "a".repeat(64),
                    allow: true,
                },
                &owner(),
            )
            .await
            .unwrap_err();
        assert_eq!(stale.code, ErrorCode::ConfirmationRequired);
        assert!(engine.snapshot.settings.network_permissions.is_empty());

        engine
            .execute(
                Command::SetNetworkPermission {
                    expected_network: fingerprint.clone(),
                    allow: false,
                },
                &owner(),
            )
            .await
            .unwrap();
        engine.check(true).await.unwrap();
        assert_eq!(engine.snapshot.session.auth, AuthState::Unauthenticated);
        assert!(engine.snapshot.last_error.is_none());
        let mut settings = persistence::read_settings(&engine.paths.config_file).unwrap();
        assert!(!settings.network_permissions[0].allowed);
        assert!(settings.trusted_networks.is_empty());

        settings.network_permissions.clear();
        engine
            .execute(
                Command::SettingsPut {
                    expected_revision: settings.revision,
                    settings,
                },
                &owner(),
            )
            .await
            .unwrap();
        assert!(network_permission_denied(&engine.snapshot));

        engine
            .execute(
                Command::SetNetworkPermission {
                    expected_network: fingerprint.clone(),
                    allow: true,
                },
                &owner(),
            )
            .await
            .unwrap();
        assert_eq!(engine.snapshot.session.auth, AuthState::Authenticated);
        assert_eq!(
            engine.snapshot.settings.trusted_networks,
            vec![fingerprint.clone()]
        );
        engine
            .execute(Command::ForgetNetworkPermission { fingerprint }, &owner())
            .await
            .unwrap();
        assert!(engine.snapshot.settings.network_permissions.is_empty());
        assert!(engine.snapshot.settings.trusted_networks.is_empty());
        assert_eq!(engine.snapshot.session.auth, AuthState::Authenticated);
    }

    #[tokio::test]
    async fn enabling_automatic_requires_the_displayed_network_and_saves_without_logging_in() {
        let (mut engine, paths) = isolated("enable-automatic");
        engine.check(false).await.unwrap();
        let fingerprint = network_fingerprint(&engine.snapshot).unwrap();

        let error = engine
            .execute(
                Command::EnableAutomatic {
                    expected_network: fingerprint.clone(),
                },
                &owner(),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Credentials);
        engine
            .execute(Command::AccountSelect { id: "demo".into() }, &owner())
            .await
            .unwrap();
        let before = engine.snapshot.settings.clone();
        let error = engine
            .execute(
                Command::EnableAutomatic {
                    expected_network: "stale".into(),
                },
                &owner(),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::ConfirmationRequired);
        assert_eq!(engine.snapshot.settings, before);
        assert_eq!(
            persistence::read_settings(&paths.config_file).unwrap(),
            before
        );

        let snapshot = engine
            .execute(
                Command::EnableAutomatic {
                    expected_network: fingerprint.clone(),
                },
                &owner(),
            )
            .await
            .unwrap()
            .snapshot()
            .unwrap();
        assert_eq!(snapshot.settings.revision, before.revision + 1);
        assert!(snapshot.settings.automatic);
        assert_eq!(snapshot.settings.trusted_networks, vec![fingerprint]);
        assert_eq!(
            persistence::read_settings(&paths.config_file).unwrap(),
            snapshot.settings
        );
        assert_eq!(snapshot.session.auth, AuthState::Unauthenticated);
        assert_eq!(engine.simulation_session.auth, AuthState::Unauthenticated);

        engine.check(true).await.unwrap();
        assert_eq!(engine.snapshot.session.auth, AuthState::Authenticated);
    }

    #[test]
    fn bit_mobile_requires_exact_wireless_ssid_on_the_active_binding() {
        let mut snapshot = Snapshot::new(Scope::User);
        snapshot.interfaces.push(NetworkInterface {
            id: "wlan".into(),
            name: "Wi-Fi".into(),
            index: 1,
            ipv4: vec![Ipv4Addr::new(10, 0, 1, 2)],
            gateway: None,
            up: true,
            wireless: true,
            ssid: Some("BIT-mobile".into()),
            virtual_adapter: false,
            alternate_adapter: false,
            dns: Vec::new(),
            dns_config: None,
            ipv6: Vec::new(),
            ipv6_details: Vec::new(),
            ipv4_mode: None,
            ipv6_enabled: None,
            ipv6_config: Default::default(),
            ipv6_maintenance: Default::default(),
        });
        assert!(!uses_system_authentication(&snapshot));
        snapshot.active_binding = snapshot.interfaces[0].binding();
        assert!(uses_system_authentication(&snapshot));
        snapshot.interfaces[0].ssid = Some("BIT-mobile-guest".into());
        assert!(!uses_system_authentication(&snapshot));
        snapshot.interfaces[0].ssid = Some("BIT-mobile".into());
        snapshot.interfaces[0].wireless = false;
        assert!(!uses_system_authentication(&snapshot));
    }

    #[tokio::test]
    async fn profiles_restore_their_own_target_and_account_without_unpausing() {
        let (mut engine, _) = isolated("profiles");
        engine
            .execute(Command::AccountSelect { id: "demo".into() }, &owner())
            .await
            .unwrap();
        engine
            .execute(
                Command::ProfileSave {
                    id: "campus".into(),
                    name: "Campus".into(),
                },
                &owner(),
            )
            .await
            .unwrap();
        let mut settings = engine.snapshot.settings.clone();
        settings.gateway.base_url = "http://10.0.0.99".into();
        settings.selected_account = None;
        let revision = settings.revision;
        engine
            .execute(
                Command::SettingsPut {
                    settings,
                    expected_revision: revision,
                },
                &owner(),
            )
            .await
            .unwrap();
        engine.execute(Command::Pause, &owner()).await.unwrap();
        engine
            .execute(
                Command::ProfileSelect {
                    id: "campus".into(),
                },
                &owner(),
            )
            .await
            .unwrap();
        assert_eq!(
            engine.snapshot.settings.gateway.base_url,
            "http://10.0.0.55"
        );
        assert_eq!(
            engine.snapshot.settings.selected_account.as_deref(),
            Some("demo")
        );
        assert!(engine.snapshot.settings.paused);
        engine.snapshot.scope = Scope::System;
        engine.snapshot.settings.gateway.base_url = "http://10.0.0.99".into();
        assert_eq!(
            engine
                .execute(
                    Command::ProfileSelect {
                        id: "campus".into()
                    },
                    &owner()
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::PermissionDenied
        );
    }
    #[test]
    fn trust_fingerprint_changes_with_network_context() {
        let (mut engine, _) = isolated("fingerprint");
        // Populate the same non-secret context that the OS collector supplies.
        engine.snapshot.active_binding = Some(NetworkBinding {
            interface_id: "test".into(),
            interface_index: 1,
            source_ip: "10.2.3.4".parse().unwrap(),
        });
        engine.snapshot.interfaces.push(NetworkInterface {
            id: "test".into(),
            name: "Test".into(),
            index: 1,
            ipv4: vec![],
            gateway: Some("10.2.3.1".parse().unwrap()),
            up: true,
            wireless: true,
            ssid: Some("Campus".into()),
            virtual_adapter: false,
            alternate_adapter: false,
            dns: Vec::new(),
            dns_config: None,
            ipv6: Vec::new(),
            ipv6_details: Vec::new(),
            ipv4_mode: None,
            ipv6_enabled: None,
            ipv6_config: Default::default(),
            ipv6_maintenance: Default::default(),
        });
        let first = network_fingerprint(&engine.snapshot).unwrap();
        engine.snapshot.interfaces[0].ssid = Some("Home".into());
        assert_ne!(first, network_fingerprint(&engine.snapshot).unwrap());
    }
    #[test]
    fn stable_networks_gradually_reduce_checks_within_the_configured_limit() {
        assert_eq!(
            (1..=5)
                .map(|n| stable_check_delay(n, 60))
                .collect::<Vec<_>>(),
            [10, 20, 40, 60, 60]
        );
        assert_eq!(stable_check_delay(u32::MAX, 5), 5);
    }
    #[test]
    fn log_retention_expires_old_events_inside_a_recently_written_file() {
        let (engine, paths) = isolated("retention");
        drop(engine);
        std::fs::create_dir_all(&paths.log_dir).unwrap();
        let path = paths.log_dir.join("engine.jsonl");
        std::fs::write(
            &path,
            format!(
                "{{\"at\":1,\"kind\":\"old\"}}\n{{\"at\":{},\"kind\":\"recent\"}}\n",
                now_secs()
            ),
        )
        .unwrap();
        prune_logs(&paths.log_dir, 14);
        let text = std::fs::read_to_string(path).unwrap();
        assert!(!text.contains("old"));
        assert!(text.contains("recent"));
    }
    #[tokio::test]
    async fn a_confirmed_lost_session_records_one_reconnect_and_online_intervals() {
        let (mut engine, _) = isolated("reconnect");
        engine
            .execute(Command::AccountSelect { id: "demo".into() }, &owner())
            .await
            .unwrap();
        engine.execute(Command::Resume, &owner()).await.unwrap();
        let started = std::time::Instant::now() - Duration::from_secs(42);
        engine.online_window = Some((started, started + Duration::from_secs(40)));
        engine.simulation_session.auth = AuthState::Unauthenticated;
        engine.check(true).await.unwrap();
        let stats = engine.history.as_ref().unwrap().statistics().unwrap();
        assert_eq!(stats.reconnects, 1);
        assert_eq!(stats.session_interruptions, 1);
        assert_eq!(stats.observed_online_seconds, 40);
        engine.check(true).await.unwrap();
        assert_eq!(
            engine
                .history
                .as_ref()
                .unwrap()
                .statistics()
                .unwrap()
                .reconnects,
            1
        );
        assert!(stats.average_recovery_ms.is_some());
    }
}
