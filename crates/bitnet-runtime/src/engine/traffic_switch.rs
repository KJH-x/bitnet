use super::*;

impl Engine {
    pub(super) fn set_traffic_switch(
        &mut self,
        rule: Option<TrafficSwitch>,
        scope: Scope,
        revision: u64,
    ) -> Result<(), AppError> {
        let mut settings = self.snapshot.settings.clone();
        if scope != self.snapshot.scope || revision != settings.revision {
            return Err(AppError::new(
                ErrorCode::Busy,
                "账号或后台设置已变化，请重新打开自动切换",
            ));
        }
        if let Some(rule) = &rule {
            rule.validate()?;
            for id in &rule.order {
                validate_account_id(id)?;
                if self.traffic_account(id).is_none() {
                    return Err(AppError::new(
                        ErrorCode::InvalidInput,
                        "请选择可用且用户名唯一的已保存账号",
                    ));
                }
            }
        }
        if settings.traffic_switch == rule {
            return Ok(());
        }
        let enabled = rule.as_ref().is_some_and(|r| !r.order.is_empty());
        let hidden = rule.is_none();
        settings.traffic_switch = rule;
        settings.revision = settings.revision.saturating_add(1);
        persistence::write_settings(&self.paths.config_file, &settings)?;
        self.snapshot.settings = settings;
        if enabled {
            self.next_check = 0;
            self.event("traffic_switch", "已启用按网关用量自动切换账号", None, None);
        } else if hidden {
            self.event("traffic_switch", "已停用自动切换账号", None, None);
        }
        Ok(())
    }

    pub(super) fn remove_from_traffic_order(settings: &mut Settings, id: &str) -> bool {
        let Some(rule) = settings.traffic_switch.as_mut() else {
            return false;
        };
        let previous_len = rule.order.len();
        rule.order.retain(|key| key != id);
        if previous_len == rule.order.len() {
            return false;
        }
        if rule.order.len() < 2 {
            settings.traffic_switch = None;
        }
        true
    }

    // Credentials and settings are separate files. Revoke the old identity
    // before replacing a vault entry, including when a deleted id is reused.
    pub(super) fn detach_traffic_identity(
        &mut self,
        id: &str,
        new_username: &str,
    ) -> Result<(), AppError> {
        if self.snapshot.settings.traffic_switch.is_none()
            || self
                .accounts
                .iter()
                .any(|a| a.id == id && a.username == new_username)
        {
            return Ok(());
        }
        let mut settings = self.snapshot.settings.clone();
        if !Self::remove_from_traffic_order(&mut settings, id) {
            return Ok(());
        }
        settings.revision = settings.revision.saturating_add(1);
        persistence::write_settings(&self.paths.config_file, &settings)?;
        self.snapshot.settings = settings;
        self.record_traffic_detachment(id);
        Ok(())
    }

    pub(super) fn record_traffic_detachment(&self, id: &str) {
        self.event(
            "traffic_switch",
            if self.snapshot.settings.traffic_switch.is_some() {
                "账号身份变更，已移出自动切换顺序"
            } else {
                "可用账号少于两个，已停用并隐藏自动切换"
            },
            Some(id),
            None,
        );
    }

    // Gateway sessions identify users by username, never by a locally assigned id.
    pub(super) fn traffic_account(&self, id: &str) -> Option<&AccountSecret> {
        let account = self.accounts.iter().find(|a| a.id == id)?;
        if account.password.is_empty()
            || self
                .accounts
                .iter()
                .any(|a| a.id != id && a.username == account.username)
            || self.failed_credential.as_deref() == Some(id)
            || self
                .snapshot
                .settings
                .blocked_accounts
                .iter()
                .any(|a| a == id)
        {
            return None;
        }
        Some(account)
    }

    pub(super) fn traffic_pair(&self, session: &GatewaySession) -> Option<(&str, &str)> {
        let s = &self.snapshot;
        let cfg = &s.settings;
        let rule = cfg.traffic_switch.as_ref()?;
        if !cfg.automatic
            || cfg.paused
            || !s.network_trusted
            || self.temporary_login.is_some()
            || s.verification_hold
            || self.vault.is_none()
            || session.auth != AuthState::Authenticated
            || session.bytes_used? < rule.limit_bytes()
            || traffic_network_restricted(s)
        {
            return None;
        }
        let user = session.username.as_deref()?;
        let index = rule
            .order
            .iter()
            .position(|id| self.traffic_account(id).is_some_and(|a| a.username == user))?;
        // A finite suffix prevents rotating through exhausted accounts forever.
        let next = rule.order[index + 1..]
            .iter()
            .find(|id| self.traffic_account(id).is_some())?;
        Some((&rule.order[index], next))
    }

    pub(super) async fn check_traffic_switch(&mut self) {
        let Some((from, to)) = self.traffic_pair(&self.snapshot.session) else {
            return;
        };
        let (Some(binding), Some(network), Some(account)) = (
            self.snapshot.active_binding.clone(),
            network_fingerprint(&self.snapshot),
            self.traffic_account(to).cloned(),
        ) else {
            return;
        };
        let (from, to) = (from.to_owned(), to.to_owned());
        let result = self
            .activate_account(
                account,
                &network,
                AccountActivation::Traffic {
                    from: &from,
                    binding: &binding,
                },
            )
            .await;
        if let Err(error) = result {
            // Normal activation has already tried to restore the old session.
            // Skip rejected credentials on subsequent probes. Never loop on a
            // timeout, ambiguous network state, or rejected password.
            self.next_check = now_secs() + self.snapshot.settings.status_interval_secs;
            if error.code == ErrorCode::Credentials
                && !self.snapshot.settings.blocked_accounts.contains(&to)
            {
                self.snapshot.settings.blocked_accounts.push(to);
                if let Err(storage) = self.persist() {
                    self.snapshot.last_error = Some(storage);
                    self.emit();
                    return;
                }
            }
            self.snapshot.last_error = Some(error);
        }
        self.emit();
    }
}
