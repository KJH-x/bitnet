use super::*;
use iced::widget::column;

impl App {
    pub(super) fn traffic_actions<'a>(&'a self, editor: &TrafficDraft) -> Element<'a, Message> {
        let s = self.snapshot.as_ref();
        let ready = self.snapshot_current
            && !self.busy
            && !self.draft.dirty
            && s.is_some_and(|s| editor.current(s));
        let enabled = s
            .and_then(|s| s.settings.traffic_switch.as_ref())
            .is_some_and(|r| !r.order.is_empty());
        let valid = editor.rule().is_some()
            && s.is_some_and(|s| editor.order.iter().all(|id| traffic_available(s, id)));
        row![
            button(
                text(if enabled {
                    self.t("停用并隐藏", "Disable and hide")
                } else {
                    self.t("隐藏入口", "Hide shortcut")
                })
                .size(13)
            )
            .on_press_maybe(ready.then_some(Message::TrafficSave(false)))
            .style(design::bare_button),
            button(
                text(if enabled {
                    self.t("保存", "Save")
                } else {
                    self.t("启用", "Enable")
                })
                .size(13)
            )
            .on_press_maybe((ready && valid).then_some(Message::TrafficSave(true)))
            .style(design::solid)
        ]
        .spacing(6)
        .align_y(alignment::Vertical::Center)
        .into()
    }

    fn traffic_usage(&self, s: &Snapshot) -> String {
        match (&s.session.auth, self.snapshot_current) {
            (_, false) | (AuthState::Unknown, _) => self.t("状态未知", "Unknown").into(),
            (AuthState::Unauthenticated, true) => self.t("未登录", "Signed out").into(),
            (AuthState::Authenticated, true) => s
                .session
                .bytes_used
                .map(format_bytes)
                .unwrap_or_else(|| self.t("暂无读数", "No reading").to_owned()),
        }
    }

    pub(super) fn traffic_dialog<'a>(&'a self, editor: &'a TrafficDraft) -> Element<'a, Message> {
        let Some(s) = &self.snapshot else {
            return Space::new().into();
        };
        let short = |title| text(title).size(12);
        let enabled = s
            .settings
            .traffic_switch
            .as_ref()
            .is_some_and(|r| !r.order.is_empty());
        let notice = if !self.snapshot_current || !editor.current(s) {
            Some(self.t(
                "后台或账号已变化，请重新打开。",
                "The engine or accounts changed. Reopen this dialog.",
            ))
        } else if self.draft.dirty {
            Some(self.t("请先保存其他设置。", "Save other settings first."))
        } else if editor.limit.parse::<u32>().unwrap_or_default() == 0 {
            Some(self.t(
                "请输入正整数 GiB。",
                "Enter a positive whole number of GiB.",
            ))
        } else if editor.order.iter().any(|id| !traffic_available(s, id)) {
            Some(self.t(
                "请移除不可用的账号，或在「管理账号」中重新验证。",
                "Remove unavailable accounts or verify them in Manage accounts.",
            ))
        } else if editor.order.len() < 2 {
            Some(self.t(
                "按使用顺序添加至少两个已保存账号。",
                "Add at least two saved accounts in the order to use them.",
            ))
        } else if !s.settings.automatic || s.settings.paused || s.verification_hold {
            Some(self.t(
                "自动登录未运行，恢复自动登录后规则才会执行。",
                "Auto sign-in is off or paused. Resume it to run this rule.",
            ))
        } else if !s.network_trusted {
            Some(self.t("等待受信任的网络。", "Waiting for a trusted network."))
        } else if bitnet_runtime::engine::traffic_network_restricted(s) {
            Some(self.t(
                "当前网络使用系统认证或受账号规则限制，自动切换暂停。",
                "System sign-in or network rules prevent switching here.",
            ))
        } else if s.session.auth == AuthState::Authenticated {
            match s.session.username.as_ref() {
                None => Some(self.t(
                    "网关未返回在线账号，等待身份确认。",
                    "Waiting for the gateway to identify the online account.",
                )),
                Some(user)
                    if !s
                        .accounts
                        .iter()
                        .any(|a| &a.username == user && editor.order.contains(&a.id)) =>
                {
                    Some(self.t(
                        "在线账号未加入顺序，当前会话会保持在线。",
                        "The online account is outside this order and will stay signed in.",
                    ))
                }
                _ => None,
            }
        } else {
            None
        };
        let usage = self.traffic_usage(s);
        let state = if enabled {
            self.t("已启用", "Enabled")
        } else {
            self.t("未启用", "Off")
        };
        let label = self.t("网关用量", "Gateway usage");
        let mut body = column![
            text(self.t(
                "后台按网关读数检查当前在线账号。达到阈值时会注销并登录下一账号，连接会短暂中断。末位保持在线。",
                "When gateway usage reaches the limit, the engine signs in to the next account. This briefly interrupts your connection. Switching stops at the last account."
            )).size(13),
            row![
                text(self.t("每个账号的阈值", "Limit per account")).size(13).width(Length::Fill),
                text_input("500", &editor.limit).on_input(Message::TrafficLimit).width(105).size(13),
                short("GiB")
            ].spacing(6).align_y(alignment::Vertical::Center),
            text(format!("{state} · {label}  {usage}")).size(12).style(design::text_style(design::muted)),
            short(self.t("流量随网关重置。关闭窗口后后台继续运行。", "Usage resets at the gateway. The rule runs with the window closed.")),
            Self::rule(false),
            text(self.t("切换顺序", "Account order")).size(13).font(design::family_medium()),
        ].spacing(8);
        if let Some(msg) = notice {
            body = body.push(
                text(msg)
                    .size(12)
                    .style(design::text_style(design::warning)),
            );
        }
        for (i, id) in editor.order.iter().enumerate() {
            let account = s.accounts.iter().find(|a| &a.id == id);
            let active = account.is_some_and(|a| {
                s.session.auth == AuthState::Authenticated
                    && s.session.username.as_ref() == Some(&a.username)
            });
            let name = account.map_or("—", |a| a.username.as_str());
            let marker = if !traffic_available(s, id) {
                self.t("不可用", "Unavailable")
            } else if active {
                self.t("在线", "Online")
            } else {
                ""
            };
            body = body.push(
                row![
                    text(format!("{}. {}  {}", i + 1, name, marker))
                        .size(13)
                        .width(Length::Fill),
                    button(short(self.t("上移", "Up")))
                        .on_press_maybe((i > 0).then_some(Message::TrafficMove(i, -1)))
                        .style(design::bare_button),
                    button(short(self.t("下移", "Down")))
                        .on_press_maybe(
                            (i + 1 < editor.order.len()).then_some(Message::TrafficMove(i, 1))
                        )
                        .style(design::bare_button),
                    button(short(self.t("移除", "Remove")))
                        .on_press(Message::TrafficInclude(id.clone()))
                        .style(design::bare_button)
                ]
                .spacing(4)
                .align_y(alignment::Vertical::Center),
            );
        }
        for account in s.accounts.iter().filter(|a| !editor.order.contains(&a.id)) {
            let available = traffic_available(s, &account.id);
            body = body.push(
                row![
                    text(&account.username).width(Length::Fill).size(13),
                    button(short(if available {
                        self.t("添加", "Add")
                    } else {
                        self.t("不可用", "Unavailable")
                    }))
                    .on_press_maybe(available.then(|| Message::TrafficInclude(account.id.clone())))
                    .style(design::bare_button)
                ]
                .align_y(alignment::Vertical::Center),
            );
        }
        self.dialog(
            self.t("自动切换", "Auto-switch"),
            body.into(),
            Message::TrafficOpen(false),
            NARROW,
            None,
        )
    }
}

fn traffic_available(s: &Snapshot, id: &str) -> bool {
    s.credential_store_available != Some(false)
        && s.accounts.iter().any(|a| {
            a.id == id
                && a.has_password
                && !s.settings.blocked_accounts.contains(&a.id)
                && !s
                    .accounts
                    .iter()
                    .any(|b| b.id != id && b.username == a.username)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traffic_usage_distinguishes_stale_unknown_signed_out_missing_and_zero() {
        let mut app = crate::tests::fixture();
        let mut snapshot = Snapshot::new(Scope::User);
        snapshot.session.bytes_used = Some(500_u64 << 30);
        assert_eq!(app.traffic_usage(&snapshot), "状态未知");
        snapshot.session.auth = AuthState::Unauthenticated;
        assert_eq!(app.traffic_usage(&snapshot), "未登录");
        snapshot.session.auth = AuthState::Authenticated;
        snapshot.session.bytes_used = None;
        assert_eq!(app.traffic_usage(&snapshot), "暂无读数");
        snapshot.session.bytes_used = Some(0);
        assert_eq!(app.traffic_usage(&snapshot), format_bytes(0));
        app.snapshot_current = false;
        assert_eq!(app.traffic_usage(&snapshot), "状态未知");
    }
}
