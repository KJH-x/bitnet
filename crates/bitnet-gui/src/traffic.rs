use super::*;
use bitnet_core::TrafficSwitch;

pub(super) struct TrafficDraft {
    pub scope: Scope,
    pub revision: u64,
    pub limit: String,
    pub order: Vec<String>,
}

impl TrafficDraft {
    pub fn move_account(&mut self, index: usize, delta: i8) {
        if let Some(other) = index.checked_add_signed(isize::from(delta)) {
            if index < self.order.len() && other < self.order.len() {
                self.order.swap(index, other);
            }
        }
    }

    pub fn rule(&self) -> Option<TrafficSwitch> {
        let rule = TrafficSwitch {
            limit_gib: self.limit.parse().ok()?,
            order: self.order.clone(),
        };
        (rule.order.len() >= 2 && rule.validate().is_ok()).then_some(rule)
    }

    pub fn current(&self, s: &Snapshot) -> bool {
        s.scope == self.scope && s.settings.revision == self.revision
    }
}

impl App {
    pub(super) fn traffic_shortcut_hint(&self) -> &'static str {
        if self.compact_dashboard() {
            self.t(
                "展开看板 → 账号卡背面 → 自动切换",
                "Expand → Accounts back → Auto-switch",
            )
        } else {
            self.t("账号卡背面 → 自动切换", "Accounts back → Auto-switch")
        }
    }

    pub(super) fn version_click(&mut self, now: Instant) -> bool {
        let (start, count) = self
            .version_clicks
            .filter(|(start, _)| now.duration_since(*start) <= Duration::from_secs(3))
            .unwrap_or((now, 0));
        self.version_clicks = (count < 4).then_some((start, count + 1));
        count == 4
    }

    pub(super) fn reveal_traffic(&mut self) -> Task<Message> {
        let Some(s) = self.snapshot.as_ref().filter(|_| self.snapshot_current) else {
            self.show_notice(
                true,
                self.t("请先连接后台", "Connect to the engine first").into(),
            );
            return Task::none();
        };
        if !s.capabilities.iter().any(|c| c == "traffic_switch") {
            self.show_notice(
                true,
                self.t(
                    "请升级后台以使用自动切换",
                    "Update the engine to use auto-switch",
                )
                .into(),
            );
            return Task::none();
        }
        if s.settings.traffic_switch.is_some() {
            self.show_notice(false, self.traffic_shortcut_hint().into());
            return Task::none();
        }
        if self.busy || self.draft.dirty {
            self.show_notice(
                true,
                self.t(
                    "请等待设置保存后再试",
                    "Wait for settings to save and try again",
                )
                .into(),
            );
            return Task::none();
        }
        self.traffic_pending = true;
        self.execute(Command::SetTrafficSwitch {
            rule: Some(TrafficSwitch::default()),
            expected_scope: s.scope,
            expected_revision: s.settings.revision,
        })
    }

    pub(super) fn open_traffic(&mut self, open: bool) -> Task<Message> {
        if self.busy {
            return Task::none();
        }
        if !open {
            self.traffic_editor = None;
        } else if let Some(s) = self.snapshot.as_ref().filter(|_| self.snapshot_current) {
            if let Some(rule) = &s.settings.traffic_switch {
                self.traffic_editor = Some(TrafficDraft {
                    scope: s.scope,
                    revision: s.settings.revision,
                    limit: rule.limit_gib.to_string(),
                    order: rule.order.clone(),
                });
            }
        }
        Task::none()
    }

    pub(super) fn save_traffic(&mut self, enable: bool) -> Task<Message> {
        let Some(draft) = self.traffic_editor.as_ref() else {
            return Task::none();
        };
        if self.busy
            || self.draft.dirty
            || !self.snapshot_current
            || !self.snapshot.as_ref().is_some_and(|s| draft.current(s))
        {
            return Task::none();
        }
        let rule = if enable {
            let Some(rule) = draft.rule() else {
                return Task::none();
            };
            Some(rule)
        } else {
            None
        };
        self.traffic_pending = true;
        self.execute(Command::SetTrafficSwitch {
            rule,
            expected_scope: draft.scope,
            expected_revision: draft.revision,
        })
    }
}
