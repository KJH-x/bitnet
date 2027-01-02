use super::*;
use iced::advanced::{
    renderer::Headless,
    widget::{
        operation::{Operation, Scrollable},
        Id,
    },
};

#[derive(Default)]
struct AddressRows {
    rows: Vec<(String, Rectangle)>,
    scrollables: Vec<Rectangle>,
    inputs: Vec<Rectangle>,
    horizontal_overflow: Vec<f32>,
    bottom: bool,
    scrolled: bool,
    labels: Vec<(String, Rectangle)>,
}

impl Operation for AddressRows {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
        visit(self);
    }

    fn text(&mut self, _: Option<&Id>, bounds: Rectangle, value: &str) {
        self.labels.push((value.to_owned(), bounds));
        if value.starts_with("2001:db8:") {
            self.rows.push((value.to_owned(), bounds));
        }
    }

    fn text_input(
        &mut self,
        _: Option<&Id>,
        bounds: Rectangle,
        _: &mut dyn iced::advanced::widget::operation::TextInput,
    ) {
        self.inputs.push(bounds);
    }

    fn scrollable(
        &mut self,
        _: Option<&Id>,
        bounds: Rectangle,
        content: Size,
        translation: iced::Vector,
        scroll: &mut dyn Scrollable,
    ) {
        self.scrolled |= translation.y.abs() > 0.;
        if self.bottom {
            use iced::advanced::widget::operation::{scrollable::RelativeOffset, Animation};
            scroll.snap_to(
                RelativeOffset {
                    x: None,
                    y: Some(1.),
                },
                Animation::Instant,
                bounds,
                content,
            );
        }
        self.scrollables.push(bounds);
        self.horizontal_overflow.push(content.width - bounds.width);
    }
}

#[derive(Default)]
struct ControlRegions {
    containers: Vec<(Rectangle, bool)>,
    pending: Option<(Rectangle, bool)>,
    labels: Vec<(String, Rectangle, Vec<Rectangle>)>,
    account_flip: Option<Rectangle>,
}

impl Operation for ControlRegions {
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle, _: &Rectangle) {
        if self.containers.last().is_some_and(|(_, flip)| *flip) {
            self.account_flip = Some(bounds);
        }
        let flip = id.is_some_and(|id| *id == Id::new(panels::ACCOUNT_FLIP_LAYOUT_ID));
        self.pending = Some((bounds, flip));
    }

    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
        let pending = self.pending.take();
        if let Some(container) = pending {
            self.containers.push(container);
        }
        visit(self);
        if pending.is_some() {
            self.containers.pop();
        }
    }

    fn text(&mut self, _: Option<&Id>, bounds: Rectangle, label: &str) {
        let ancestors = self
            .containers
            .iter()
            .rev()
            .map(|(bounds, _)| *bounds)
            .collect();
        self.labels.push((label.into(), bounds, ancestors));
    }
}

impl ControlRegions {
    fn button(
        &self,
        caption: &str,
        container_depth: usize,
        renderer: &iced::Renderer,
    ) -> Rectangle {
        let (_, label, ancestors) = self
            .labels
            .iter()
            .find(|(text, _, _)| text == caption)
            .unwrap_or_else(|| panic!("Missing button label {caption}"));
        let button = ancestors[container_depth];
        let mut full: Element<'_, Message> =
            text(caption).size(12).wrapping(text::Wrapping::None).into();
        let mut tree = Tree::empty();
        tree.diff(full.as_widget_mut());
        let natural = full.as_widget_mut().layout(
            &mut tree,
            renderer,
            &layout::Limits::new(Size::ZERO, Size::new(1024., 100.)),
        );
        let needed = natural.size();
        assert!(
            needed.width <= label.width + 0.5 && needed.height <= label.height + 0.5,
            "{caption} requires {needed:?} but has {label:?}"
        );
        assert!(
            button.x <= label.x + 0.5
                && button.y <= label.y + 0.5
                && label.x + label.width <= button.x + button.width + 0.5
                && label.y + label.height <= button.y + button.height + 0.5,
            "{caption} label {label:?} must fit its button {button:?}"
        );
        button
    }
}

#[tokio::test]
async fn selected_and_online_accounts_have_distinct_actions_and_delete_protection() {
    let mut app = crate::tests::login_fixture();
    let snapshot = app.snapshot.as_mut().unwrap();
    snapshot.settings.selected_account = Some("first".into());
    snapshot.session.auth = AuthState::Authenticated;
    snapshot.session.username = Some("B".into());
    for (id, username) in [("first", "A"), ("second", "B"), ("third", "C")] {
        snapshot.accounts.push(AccountInfo {
            id: id.into(),
            username: username.into(),
            has_password: true,
        });
    }
    for language in [Language::Chinese, Language::English] {
        app.language = language;
        assert_eq!(app.saved_account_action(true), app.t("选用", "Select"));
        assert_eq!(app.saved_account_action(false), app.t("切换", "Switch"));
        for (id, username, protected) in [
            ("first", "A", true),
            ("second", "B", true),
            ("third", "C", false),
        ] {
            let _ = app.update(Message::Ask(Confirmation::DeleteAccount {
                id: id.into(),
                unlock_at: None,
                logout: None,
            }));
            let confirmation = app.confirmation.as_ref().unwrap();
            assert_eq!(
                app.delete_target(confirmation),
                Some((app.t("账号", "Account"), username))
            );
            assert_eq!(confirmation.is_locked(), protected);
        }
    }
    app.snapshot.as_mut().unwrap().session.auth = AuthState::Unauthenticated;
    assert_eq!(app.saved_account_action(false), "Sign in");
    assert!(!app.is_current_account("second"));
}

#[test]
fn deleting_a_network_item_identifies_it_by_name() {
    let mut app = crate::tests::fixture();
    app.draft.settings.rules.push(bitnet_core::NetworkRule {
        id: "rule-42".into(),
        name: "Guest".into(),
        interface_id: None,
        ssid: Some("Guest".into()),
        gateway: None,
        account_id: None,
        ignore: true,
        priority: 5,
    });
    let settings = &mut app.snapshot.as_mut().unwrap().settings;
    settings.profiles.push(bitnet_core::NetworkProfile {
        id: "profile-42".into(),
        name: "Lab".into(),
        gateway: settings.gateway.clone(),
        interface_id: None,
        interface_ssid: None,
        account_id: None,
        rules: vec![],
    });
    for language in [Language::Chinese, Language::English] {
        app.language = language;
        assert_eq!(
            app.delete_target(&Confirmation::DeleteRule("rule-42".into())),
            Some((app.t("网络规则", "Rule"), "Guest"))
        );
        assert_eq!(
            app.delete_target(&Confirmation::DeleteProfile("profile-42".into())),
            Some((app.t("认证环境", "Profile"), "Lab"))
        );
        assert_eq!(app.delete_target(&Confirmation::Logout), None);
    }
}

fn ipv6_host_adapter() -> bitnet_core::NetworkInterface {
    let mut adapter = crate::tests::login_fixture()
        .snapshot
        .unwrap()
        .interfaces
        .remove(0);
    adapter.id = "00112233-4455-6677-8899-aabbccddeeff".into();
    adapter.name = "vEthernet (External)".into();
    adapter.virtual_adapter = true;
    adapter.alternate_adapter = true;
    adapter.ipv6_enabled = Some(true);
    adapter.ipv6_maintenance = bitnet_core::Ipv6MaintenanceRole::Connected;
    adapter.ipv6_config = bitnet_core::Ipv6Config {
        dhcp: Some(true),
        managed: Some(true),
        router_discovery: Some(true),
        trusted: true,
    };
    adapter.ipv6_details.push(Ipv6AddressInfo {
        state: bitnet_core::Ipv6AddressState::Deprecated,
        prefix_origin: bitnet_core::Ipv6Origin::Dhcp,
        valid_lifetime: bitnet_core::Ipv6Lifetime::Seconds(3600),
        ..Ipv6AddressInfo::unknown("2001:da8::1".parse().unwrap())
    });
    adapter
}

#[test]
fn ipv6_pending_policy_explains_unavailable_actions_once() {
    let mut app = crate::tests::fixture();
    for language in [Language::English, Language::Chinese] {
        app.language = language;
        let mut adapter = ipv6_host_adapter();
        adapter.ipv6_config.trusted = false;
        for binding in [Some(true), Some(false), None] {
            adapter.ipv6_enabled = binding;
            for editable in [true, false] {
                let (caption, operable) = app.ipv6_maintenance_caption(&adapter, editable);
                let pending = app.t("策略待刷新", "Policy pending refresh");
                assert_eq!(caption.matches(pending).count(), 1);
                assert!(!caption.contains(app.t("只读", "Read only")));
                assert!(!operable);
            }
            adapter.ipv6_details.clear();
        }
        adapter.ipv6_config.trusted = true;
        adapter.ipv6_enabled = Some(true);
        let (restricted, operable) = app.ipv6_maintenance_caption(&adapter, false);
        assert!(restricted.contains(app.t("只读", "Read only")));
        assert!(!operable);
        assert!(app.ipv6_maintenance_caption(&adapter, true).1);
    }
}

#[test]
fn ipv6_maintenance_checks_host_role_binding_and_current_address_source() {
    use bitnet_core::{Ipv6MaintenanceRole as Role, Ipv6Origin};
    let mut app = crate::tests::fixture();
    let mut adapter = ipv6_host_adapter();
    let interface = ipv6_maintenance_target(&adapter).unwrap();
    let renew = MaintenanceAction::RenewDhcpv6 {
        interface: interface.clone(),
    };
    let refresh = MaintenanceAction::RefreshSlaac {
        interface: interface.clone(),
    };
    let enable = MaintenanceAction::EnableIpv6 { interface };
    assert!(ipv6_action_available(&adapter, &renew));
    assert!(!ipv6_action_available(&adapter, &refresh));
    assert!(!ipv6_action_available(&adapter, &enable));
    for language in [Language::English, Language::Chinese] {
        app.language = language;
        let caption = app.ipv6_address_summary(&adapter);
        assert!(caption.contains(app.t("DHCPv6 已弃用", "DHCPv6 deprecated")));
        assert!(caption.contains(app.t("无首选地址", "No preferred address")));
    }
    adapter.ipv6_details[0].prefix_origin = Ipv6Origin::RouterAdvertisement;
    assert!(!ipv6_action_available(&adapter, &renew));
    assert!(ipv6_action_available(&adapter, &refresh));
    adapter.ipv6_details[0].prefix_origin = Ipv6Origin::Manual;
    assert!(!ipv6_action_available(&adapter, &renew));
    assert!(!ipv6_action_available(&adapter, &refresh));
    assert!(app.ipv6_address_summary(&adapter).contains("静态配置"));
    adapter.ipv6_details.clear();
    adapter.ipv6_config.dhcp = Some(true);
    adapter.ipv6_config.managed = Some(true);
    assert!(ipv6_action_available(&adapter, &renew));
    assert!(!app.ipv6_address_summary(&adapter).contains("DHCPv6"));
    adapter.ipv6_config.dhcp = None;
    assert!(!ipv6_action_available(&adapter, &renew));
    adapter.ipv6_config.trusted = false;
    assert!(!ipv6_action_available(&adapter, &enable));
    adapter.ipv6_config.trusted = true;
    adapter.ipv6_config.dhcp = Some(true);
    adapter.ipv6_enabled = Some(false);
    assert!(ipv6_action_available(&adapter, &enable));
    assert!(!ipv6_action_available(&adapter, &renew));
    for role in [
        Role::Disconnected,
        Role::NoHost,
        Role::HostOnly,
        Role::Unsupported,
        Role::Unknown,
    ] {
        adapter.ipv6_maintenance = role;
        assert!(ipv6_maintenance_target(&adapter).is_none());
        assert!(!ipv6_action_available(&adapter, &enable));
    }
}

#[tokio::test]
async fn ipv6_mixed_source_controls_fit_compact_and_normal_widths() {
    let renderer =
        <iced::Renderer as Headless>::new(renderer::Settings::default(), Some("vello-cpu"))
            .await
            .unwrap();
    let mut app = crate::tests::fixture();
    let mut adapter = ipv6_host_adapter();
    adapter.ipv6_details.push(Ipv6AddressInfo {
        state: bitnet_core::Ipv6AddressState::Preferred,
        prefix_origin: bitnet_core::Ipv6Origin::RouterAdvertisement,
        ..Ipv6AddressInfo::unknown("2001:da8::2".parse().unwrap())
    });
    for language in [Language::English, Language::Chinese] {
        app.language = language;
        let caption = app.ipv6_address_summary(&adapter);
        assert!(caption.contains("SLAAC") && caption.contains("DHCPv6"));
        assert!(!caption.contains(app.t("无首选地址", "No preferred address")));
        for width in [228., 476.] {
            let viewport = Size::new(width, 240.);
            let mut view = app.ipv6_actions(&adapter);
            let mut tree = Tree::empty();
            tree.diff(view.as_widget_mut());
            let node = view.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, viewport),
            );
            let mut output = AddressRows::default();
            view.as_widget_mut().operate(
                &mut tree,
                Layout::new(&node),
                &Rectangle::with_size(viewport),
                &renderer,
                &mut output,
            );
            assert_eq!(output.labels.len(), 4);
            for name in [
                app.t("续租 DHCPv6", "Renew DHCPv6"),
                app.t(
                    "强制刷新 SLAAC（重置 IPv6 绑定）",
                    "Force Refresh SLAAC (Reset IPv6 Binding)",
                ),
                app.t("禁用 IPv6", "Disable IPv6"),
                app.t("推荐修复：续租 DHCPv6", "Recommended: Renew DHCPv6"),
            ] {
                let (_, bounds) = output
                    .labels
                    .iter()
                    .find(|(label, _)| label == name)
                    .unwrap();
                assert!(bounds.x >= 0. && bounds.x + bounds.width <= width + 0.5);
                assert!(bounds.height > 0. && bounds.y + bounds.height <= viewport.height);
            }
            for pair in output.labels.windows(2) {
                let (a, b) = (pair[0].1, pair[1].1);
                assert!(a.x + a.width <= b.x || a.y + a.height <= b.y);
            }
        }
    }
    let mut reverse = ipv6_host_adapter();
    reverse.ipv6_details = vec![
        Ipv6AddressInfo {
            state: bitnet_core::Ipv6AddressState::Preferred,
            prefix_origin: bitnet_core::Ipv6Origin::Dhcp,
            suffix_origin: bitnet_core::Ipv6Origin::Dhcp,
            ..Ipv6AddressInfo::unknown("2001:da8::1".parse().unwrap())
        },
        Ipv6AddressInfo {
            state: bitnet_core::Ipv6AddressState::Deprecated,
            prefix_origin: bitnet_core::Ipv6Origin::RouterAdvertisement,
            ..Ipv6AddressInfo::unknown("2001:da8::2".parse().unwrap())
        },
    ];
    for language in [Language::English, Language::Chinese] {
        app.language = language;
        let viewport = Size::new(476., 240.);
        let mut view = app.ipv6_actions(&reverse);
        let mut tree = Tree::empty();
        tree.diff(view.as_widget_mut());
        let node = view.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, viewport),
        );
        let mut output = AddressRows::default();
        view.as_widget_mut().operate(
            &mut tree,
            Layout::new(&node),
            &Rectangle::with_size(viewport),
            &renderer,
            &mut output,
        );
        for name in [
            app.t("强制续租 DHCPv6", "Force Renew DHCPv6"),
            app.t(
                "刷新 SLAAC（重置 IPv6 绑定）",
                "Refresh SLAAC (Reset IPv6 Binding)",
            ),
            app.t("推荐修复：刷新 SLAAC", "Recommended: Refresh SLAAC"),
        ] {
            assert!(output.labels.iter().any(|(label, _)| label == name));
        }
    }
    let mut untrusted = reverse.clone();
    untrusted.ipv6_config.trusted = false;
    let viewport = Size::new(476., 240.);
    let mut view = app.ipv6_actions(&untrusted);
    let mut tree = Tree::empty();
    tree.diff(view.as_widget_mut());
    let node = view.as_widget_mut().layout(
        &mut tree,
        &renderer,
        &layout::Limits::new(Size::ZERO, viewport),
    );
    let mut output = AddressRows::default();
    view.as_widget_mut().operate(
        &mut tree,
        Layout::new(&node),
        &Rectangle::with_size(viewport),
        &renderer,
        &mut output,
    );
    assert!(output.labels.is_empty());
}

#[tokio::test]
async fn quick_login_save_uses_the_warning_shown_before_a_new_session_started() {
    let mut app = crate::tests::login_fixture();
    app.snapshot.as_mut().unwrap().session.auth = AuthState::Unauthenticated;
    let _ = app.update(Message::OpenQuickLogin);
    let _ = app.update(Message::UsernameChanged("fixture-user".into()));
    let _ = app.update(Message::PasswordChanged("fixture-password".into()));
    let (_, verify) = app.quick_login_messages(app.quick_login.as_ref().unwrap());
    app.snapshot.as_mut().unwrap().session.auth = AuthState::Authenticated;
    let _ = app.update(verify.unwrap());
    assert!(!app.busy);
    assert!(app.credential_request.is_none());
    assert!(app.notice.as_ref().is_some_and(|(error, _)| *error));
    let (_, verify) = app.quick_login_messages(app.quick_login.as_ref().unwrap());
    let _ = app.update(verify.unwrap());
    assert!(app.credential_request == Some(CredentialRequest::VerifyQuickLogin));
}

#[tokio::test]
async fn compact_quick_login_keeps_both_actions_visible_and_enter_never_saves() {
    use iced::{advanced::widget::operation::focusable, keyboard};
    let renderer = <iced::Renderer as Headless>::new(
        renderer::Settings {
            text_size: iced::Pixels(design::get().typography.body),
            ..Default::default()
        },
        Some("vello-cpu"),
    )
    .await
    .unwrap();
    let size = Size::new(320., 262.);
    let bounds = Rectangle::with_size(size);
    let mut app = crate::tests::login_fixture();
    app.dashboard.compact = true;
    app.dashboard.size = Some(size);
    let _ = app.update(Message::OpenQuickLogin);
    let _ = app.update(Message::UsernameChanged("fixture-user".into()));
    let _ = app.update(Message::PasswordChanged("fixture-password".into()));
    for language in [Language::Chinese, Language::English] {
        app.language = language;
        for auth in [
            AuthState::Unauthenticated,
            AuthState::Unknown,
            AuthState::Authenticated,
        ] {
            app.snapshot.as_mut().unwrap().session.auth = auth.clone();
            let mut view = app.quick_login_view(app.quick_login.as_ref().unwrap());
            let mut tree = Tree::empty();
            tree.diff(view.as_widget_mut());
            let node =
                view.as_widget_mut()
                    .layout(&mut tree, &renderer, &layout::Limits::new(size, size));
            let mut ui = AddressRows::default();
            view.as_widget_mut().operate(
                &mut tree,
                Layout::new(&node),
                &bounds,
                &renderer,
                &mut ui,
            );
            let find = |caption: &str| {
                ui.labels
                    .iter()
                    .find(|(s, _)| s == caption)
                    .unwrap_or_else(|| panic!("missing {caption}"))
                    .1
            };
            let once = find(app.t("单次登录", "Sign in once"));
            let save = find(app.t("验证并保存", "Verify & save"));
            let body = ui.scrollables[0];
            assert_eq!(ui.inputs.len(), 2);
            assert!(ui
                .inputs
                .iter()
                .all(|input| input.y >= body.y
                    && input.y + input.height <= body.y + body.height + 0.5));
            assert!(once.y >= body.y + body.height && once.x + once.width < save.x);
            assert!(save.x + save.width <= size.width && once.y == save.y);
            assert!(once.height > 0. && save.height > 0. && save.y + save.height <= size.height);
            assert_eq!(
                ui.labels
                    .iter()
                    .any(|(s, _)| s.contains(app.t("远程桌面", "Remote Desktop"))),
                auth != AuthState::Unauthenticated
            );
            let (_, verify) = app.quick_login_messages(app.quick_login.as_ref().unwrap());
            assert!(
                matches!(verify, Some(Message::AccountSave { allow_sign_out, .. })
                if allow_sign_out == (auth != AuthState::Unauthenticated))
            );

            for id in ["quick-login-username", "quick-login-password"] {
                view.as_widget_mut().operate(
                    &mut tree,
                    Layout::new(&node),
                    &bounds,
                    &renderer,
                    &mut focusable::focus(Id::new(id)),
                );
                let mut bus = iced::advanced::shell::Bus::new();
                view.as_widget_mut().update(
                    &mut tree,
                    &iced::Event::Keyboard(keyboard::Event::KeyPressed {
                        key: keyboard::Key::Named(keyboard::key::Named::Enter),
                        modified_key: keyboard::Key::Named(keyboard::key::Named::Enter),
                        physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Enter),
                        location: keyboard::Location::Standard,
                        modifiers: keyboard::Modifiers::empty(),
                        text: None,
                        repeat: false,
                    }),
                    Layout::new(&node),
                    mouse::Cursor::Unavailable,
                    &renderer,
                    &mut iced::advanced::Shell::new(
                        &iced::advanced::graphics::core::window::Headless,
                        iced::advanced::shell::Waker::noop(),
                        &mut bus,
                    ),
                    &bounds,
                );
                let mut messages = bus.drain();
                let (message, _) = messages
                    .next()
                    .expect("Enter should submit the focused field");
                assert!(messages.next().is_none());
                if id == "quick-login-username" {
                    assert!(matches!(message, Message::MoveFocus(false)));
                } else if auth == AuthState::Authenticated {
                    assert!(matches!(message, Message::IgnoreEnter));
                } else {
                    assert!(
                        matches!(message, Message::TemporaryLogin { username, .. } if username == "fixture-user")
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn dashboard_footer_and_compact_toolbar_fit_their_controls() {
    for bytes in [
        include_bytes!("../../assets/fonts/BitNetHanSansSC-Regular-3755.otf").as_slice(),
        include_bytes!("../../assets/fonts/BitNetHanSansSC-Medium-3755.otf").as_slice(),
    ] {
        iced::advanced::graphics::text::font_system()
            .write()
            .unwrap()
            .load_font(bytes.into());
    }
    let renderer = <iced::Renderer as Headless>::new(
        renderer::Settings {
            font: design::family(),
            text_size: iced::Pixels(design::get().typography.body),
            line_height: text::LineHeight::Relative(design::get().typography.line_height),
            ..Default::default()
        },
        Some("vello-cpu"),
    )
    .await
    .unwrap();
    let regions = |app: &App, size: Size| {
        let mut view = app.shell();
        let mut tree = Tree::empty();
        tree.diff(view.as_widget_mut());
        let node =
            view.as_widget_mut()
                .layout(&mut tree, &renderer, &layout::Limits::new(size, size));
        let mut output = ControlRegions::default();
        view.as_widget_mut().operate(
            &mut tree,
            Layout::new(&node),
            &Rectangle::with_size(size),
            &renderer,
            &mut output,
        );
        output
    };
    let separated = |left: Rectangle, right: Rectangle| {
        assert!(
            left.x + left.width + 1. <= right.x,
            "Adjacent controls overlap: {left:?} and {right:?}"
        );
    };

    let mut app = crate::tests::login_fixture();
    app.snapshot.as_mut().unwrap().session.auth = AuthState::Authenticated;
    app.page = Page::Dashboard;
    for language in [Language::Chinese, Language::English] {
        app.language = language;
        for (compact, size) in [
            (true, Size::new(320., 262.)),
            (false, Size::new(860., 480.)),
        ] {
            app.dashboard.compact = compact;
            app.dashboard.size = Some(size);
            for portable in [true, false] {
                app.portable = portable;
                app.dashboard.back = 1;
                let controls = regions(&app, size);
                let has = |value: &str| controls.labels.iter().any(|(text, _, _)| text == value);
                assert_eq!(has(app.t("便捷模式", "Portable")), portable);
                assert_eq!(has(app.t("后台服务", "Service")), !portable);
            }
        }

        app.language = language;
        app.dashboard.compact = false;
        app.dashboard.back = 0;
        let size = Size::new(860., 480.);
        app.dashboard.size = Some(size);
        let controls = regions(&app, size);
        let add = controls.button(app.t("添加校园账号", "Add account"), 1, &renderer);
        let manage = controls.button(app.t("管理账号", "Manage accounts"), 1, &renderer);
        let flip = controls.account_flip.expect("Account panel flip button");
        separated(add, manage);
        separated(manage, flip);

        app.dashboard.compact = true;
        let size = Size::new(320., 262.);
        app.dashboard.size = Some(size);
        for back in [false, true] {
            app.dashboard.back = u8::from(back);
            let controls = regions(&app, size);
            let expand = controls.button(app.t("展开看板", "Expand"), 2, &renderer);
            let settings = controls.button(
                if back {
                    app.t("回到主面板", "Home")
                } else {
                    app.t("转到设置页", "Settings")
                },
                2,
                &renderer,
            );
            let hide = controls.button(app.t("隐藏", "Hide"), 1, &renderer);
            separated(expand, settings);
            separated(settings, hide);
            assert!(hide.x + hide.width <= size.width);
        }
    }
}

#[tokio::test]
async fn connection_status_fits_four_ipv6_addresses_at_minimum_window_size() {
    let renderer = <iced::Renderer as Headless>::new(
        renderer::Settings {
            font: design::family(),
            text_size: iced::Pixels(design::get().typography.body),
            line_height: text::LineHeight::Relative(design::get().typography.line_height),
            ..Default::default()
        },
        Some("vello-cpu"),
    )
    .await
    .unwrap();
    for language in [Language::Chinese, Language::English] {
        for address_count in [0, 1, 4, 5, 8] {
            let mut app = crate::tests::fixture();
            app.language = language;
            app.ips_revealed = true;
            let addresses = (1..=address_count)
                .map(|number| format!("2001:db8:1234:5678:9abc:def0:1234:{number}"))
                .collect::<Vec<_>>();
            app.snapshot.as_mut().unwrap().connection_ipv6.addresses = addresses
                .iter()
                .map(|address| Ipv6AddressInfo::unknown(address.parse().unwrap()))
                .collect();

            let size = Size::new(840.0, 600.0);
            let viewport = Rectangle::with_size(size);
            let limits = layout::Limits::new(size, size);
            let mut view = app.status_view(size);
            let mut tree = Tree::empty();
            tree.diff(view.as_widget_mut());
            let node = view.as_widget_mut().layout(&mut tree, &renderer, &limits);
            let mut output = AddressRows::default();
            view.as_widget_mut().operate(
                &mut tree,
                Layout::new(&node),
                &viewport,
                &renderer,
                &mut output,
            );
            let visible = output
                .rows
                .iter()
                .map(|(value, _)| value)
                .collect::<Vec<_>>();
            assert_eq!(visible, addresses.iter().take(4).collect::<Vec<_>>());
            assert!(output.scrollables.is_empty());
            for (_, bounds) in &output.rows {
                assert!(bounds.height > 0.0);
                assert!(
                    bounds.x >= 0.
                        && bounds.y >= 0.
                        && bounds.x + bounds.width <= viewport.width
                        && bounds.y + bounds.height <= viewport.height
                );
            }
            for pair in output.rows.windows(2) {
                assert!(pair[1].1.y >= pair[0].1.y + pair[0].1.height);
            }
        }
    }
}

#[tokio::test]
async fn browser_detection_fits_the_network_panel_and_compact_dialog() {
    use bitnet_platform::browser_detection::{
        Browser, BrowserReport, Observation, ProbeStatus, Report, Source,
    };

    let renderer =
        <iced::Renderer as Headless>::new(renderer::Settings::default(), Some("vello-cpu"))
            .await
            .unwrap();
    let mut app = crate::tests::login_fixture();
    let snapshot = app.snapshot.as_mut().unwrap();
    snapshot.session.auth = AuthState::Authenticated;
    snapshot.health.ipv6 = Health::Healthy;
    snapshot.health.ipv6_probes.push(
        serde_json::from_value(serde_json::json!({
            "target": 1, "attempted": 1, "succeeded": 1, "timed_out": false, "elapsed_ms": 342
        }))
        .unwrap(),
    );
    let inspect = |mut view: Element<'_, Message>, size| {
        let mut tree = Tree::empty();
        tree.diff(view.as_widget_mut());
        let node =
            view.as_widget_mut()
                .layout(&mut tree, &renderer, &layout::Limits::new(size, size));
        let mut output = AddressRows::default();
        view.as_widget_mut().operate(
            &mut tree,
            Layout::new(&node),
            &Rectangle::with_size(size),
            &renderer,
            &mut output,
        );
        output
    };
    for language in [Language::Chinese, Language::English] {
        app.language = language;
        app.page = Page::Dashboard;
        app.dashboard.compact = false;
        app.browser_detection_open = false;
        app.browser_detection_scan = BrowserDetectionScan::Preview;
        app.snapshot_current = true;
        let size = Size::new(860., 480.);
        app.dashboard.size = Some(size);
        let output = inspect(app.shell(), size);
        let bounds = |name: &str| {
            output
                .labels
                .iter()
                .find(|(label, _)| label == name)
                .unwrap_or_else(|| panic!("Missing {name}"))
                .1
        };
        let ipv6 = bounds("IPv6");
        let browser = bounds(app.t("浏览器", "Browsers"));
        let count = bounds("2/2");
        bounds(app.t("最近 24 小时统计", "Last 24 h statistics"));
        let ipv6_time = bounds("342 ms");
        let (_, badge) = output
            .labels
            .iter()
            .find(|(label, bounds)| {
                label == app.t("正常", "OK") && (bounds.center().y - count.center().y).abs() < 1.
            })
            .expect("browser health badge beside the count");
        let footer = bounds(app.t("诊断", "Diagnostics"));
        assert!(ipv6.y + ipv6.height <= browser.y);
        assert!(browser.y + browser.height <= footer.y);
        assert!((browser.x - ipv6.x).abs() < 0.5);
        assert!((browser.height - ipv6.height).abs() < 0.5);
        assert!((count.x + count.width - ipv6_time.x - ipv6_time.width).abs() < 0.5);
        assert!((badge.x - count.x - count.width - 12.).abs() < 0.5);

        // A recreated GUI reuses a fresh aggregate until the background
        // check returns. Neither state needs a click to start reading.
        app.browser_detection_scan = BrowserDetectionScan::Reading {
            previous: None,
            cached: Some((2, 2)),
        };
        let restored = inspect(app.shell(), size);
        for expected in ["2/2", app.t("正常", "OK")] {
            assert!(restored.labels.iter().any(|(label, _)| label == expected));
        }
        app.browser_detection_open = true;
        let cached = inspect(app.shell(), size);
        assert!(cached.labels.iter().any(|(label, _)| {
            label == app.t("上次读取 2/2，正在更新", "Last read 2/2 · Updating…")
        }));
        assert!(cached.horizontal_overflow.iter().all(|width| *width <= 0.5));
        app.browser_detection_open = false;
        app.browser_detection_scan = BrowserDetectionScan::Reading {
            previous: None,
            cached: None,
        };
        let initial = inspect(app.shell(), size);
        assert!(initial
            .labels
            .iter()
            .any(|(v, _)| v == app.t("检测中", "Testing")));
        assert!(initial
            .horizontal_overflow
            .iter()
            .all(|width| *width <= 0.5));

        app.browser_detection_scan = BrowserDetectionScan::Slow;
        let timeout = inspect(app.shell(), size);
        assert!(timeout
            .labels
            .iter()
            .any(|(v, _)| v == app.t("超时", "Timeout")));
        assert!(timeout
            .horizontal_overflow
            .iter()
            .all(|width| *width <= 0.5));
        app.browser_detection_open = true;
        let slow = inspect(app.shell(), size);
        assert!(slow.labels.iter().any(|(label, _)| {
            label
                == app.t(
                    "检测耗时较长，仍在后台进行。",
                    "This check is taking longer than expected and is still running in the background.",
                )
        }));
        app.browser_detection_open = false;

        app.dashboard.compact = true;
        app.page = Page::Status;
        app.browser_detection_open = true;
        app.browser_detection_scan = BrowserDetectionScan::Complete(Arc::new(Report {
            system: vec![Observation::new(Source::SystemProxy, ProbeStatus::Observed)],
            browsers: vec![BrowserReport {
                browser: Browser::Chrome,
                status: ProbeStatus::Observed,
                observations: vec![Observation::new(
                    Source::TargetRequest,
                    ProbeStatus::NotTested,
                )],
            }],
        }));
        let size = Size::new(320., 262.);
        app.dashboard.size = Some(size);
        let output = inspect(app.shell(), size);
        assert!(output.labels.iter().any(|(value, _)| {
            value
                == &format!(
                    "{} · 0/1",
                    app.t("未能完整读取配置", "No complete settings reads")
                )
        }));
        let (_, refresh) = output
            .labels
            .iter()
            .find(|(label, _)| label == app.t("重新读取", "Read again"))
            .expect("fixed refresh action");
        assert!(refresh.height > 10. && refresh.y + refresh.height < size.height);
        assert!(output.horizontal_overflow.iter().all(|width| *width <= 0.5));

        app.page = Page::Dashboard;
        app.browser_detection_open = false;
        app.snapshot_current = false;
        let output = inspect(app.shell(), size);
        let (_, entry) = output
            .labels
            .iter()
            .find(|(label, _)| label == app.t("浏览器", "Browsers"))
            .expect("browser detection with engine disconnected");
        assert!(entry.y + entry.height <= size.height);
        let message = app.t("后台连接超时", "Engine connection timed out");
        app.connection_error = Some(AppError::new(ErrorCode::Unavailable, message));
        for portable in [true, false] {
            app.portable = portable;
            let output = inspect(app.shell(), size);
            let find = |text: &str| {
                output
                    .labels
                    .iter()
                    .find(|(label, _)| label == text)
                    .map(|(_, r)| *r)
            };
            let browser = find(app.t("浏览器", "Browsers")).unwrap();
            let error = find(message).unwrap();
            assert!(browser.y + browser.height < error.y);
            assert!(error.y + error.height <= size.height);
            assert_eq!(
                find(app.t("后台服务", "Background service")).is_some(),
                !portable
            );
            assert!(output.horizontal_overflow.iter().all(|width| *width <= 0.5));
        }
        app.connection_error = None;
    }
}

#[tokio::test]
async fn render_client_surfaces() {
    for bytes in [
        include_bytes!("../../assets/fonts/BitNetHanSansSC-Regular-3755.otf").as_slice(),
        include_bytes!("../../assets/fonts/BitNetHanSansSC-Medium-3755.otf").as_slice(),
    ] {
        iced::advanced::graphics::text::font_system()
            .write()
            .unwrap()
            .load_font(bytes.into());
    }

    let mut app = crate::tests::login_fixture();
    app.statistics = Some(Statistics {
        login_successes: 28,
        events: 1175,
        health_anomalies: 199,
        average_recovery_ms: Some(104),
        last_success_at: Some(bitnet_core::now_secs().saturating_sub(10606 * 60)),
        longest_observed_online_seconds: 8964,
        reconnects: 2,
        login_failures: 1,
        observed_online_seconds: 144720,
        today_login_successes: 4,
        today_login_failures: 1,
        today_reconnects: 1,
        today_events: 6,
        today_observed_online_seconds: 25800,
        today_longest_observed_online_seconds: 14400,
        today_session_interruptions: 1,
        today_health_anomalies: 2,
        today_last_success_at: Some(bitnet_core::now_secs().saturating_sub(3600)),
        today_average_recovery_ms: Some(120),
        ..Statistics::default()
    });
    for (id, kind) in [
        "health_degraded",
        "reconnect",
        "environment_observed",
        "session_lost",
    ]
    .into_iter()
    .enumerate()
    {
        app.dashboard.events.push(bitnet_core::HistoryEvent {
            id: id as i64,
            at: bitnet_core::now_secs().saturating_sub(id as u64 * 600),
            kind: kind.into(),
            message: String::new(),
            account: None,
            duration_ms: None,
            details: (id == 0).then(|| {
                serde_json::json!({
                    "auth_state": "authenticated", "level": "warning",
                    "health":{"probes":[
                        {"target":1,"outcome":"timeout","elapsed_ms":5000},
                        {"target":2,"outcome":"unexpected_status","status":302,"elapsed_ms":23}
                    ],"dns":{"result":"ok","elapsed_ms":4},"ipv6_status":"normal"}
                })
            }),
        });
    }

    for (id, kind, age) in [
        (4i64, "health_degraded", 3u64 * 3600),
        (5, "login_failure", 8 * 3600),
        (6, "session_lost", 2 * 86400),
        (7, "account_verification_failed", 4 * 86400),
        (8, "health_degraded", 6 * 86400),
        (9, "session_lost", 9 * 86400),
    ] {
        app.dashboard.events.push(bitnet_core::HistoryEvent {
            id,
            at: bitnet_core::now_secs().saturating_sub(age),
            kind: kind.into(),
            message: String::new(),
            account: None,
            duration_ms: None,
            details: None,
        });
    }

    let s = app.snapshot.as_mut().unwrap();
    s.session.auth = AuthState::Authenticated;
    s.session.username = Some("1020250001".into());
    s.state = EngineState::Online;
    s.session.bytes_used = Some(11400000000);
    s.session.online_seconds = Some(153000);
    s.session.balance = Some(36.5);
    s.interfaces[0].name = "Ethernet (HoneypotExt)".into();
    s.settings.selected_account = Some("0".into());
    s.network_trusted = true;
    s.capabilities.push("network_permissions".into());
    s.capabilities.push("clear_logs".into());
    s.capabilities.push("enable_automatic".into());
    s.connection_ipv6.status = LocalIpv6Status::Normal;
    s.connection_ipv6.addresses = ["2001:db8::1", "2001:db8::2"]
        .iter()
        .map(|ip| Ipv6AddressInfo::unknown(ip.parse().unwrap()))
        .collect();
    s.connection_ipv6.addresses[0].state = bitnet_core::Ipv6AddressState::Preferred;
    s.app_version = bitnet_core::APP_VERSION.to_string();
    s.settings.automatic = true;
    s.settings.gui_autostart = false;
    s.settings.rules = vec![
        bitnet_core::NetworkRule {
            id: "rule-campus".into(),
            name: "校园有线优先".into(),
            interface_id: Some("ethernet".into()),
            ssid: None,
            gateway: Some("10.1.2.1".parse().unwrap()),
            account_id: Some("0".into()),
            ignore: false,
            priority: 10,
        },
        bitnet_core::NetworkRule {
            id: "rule-guest".into(),
            name: "忽略访客网络".into(),
            interface_id: None,
            ssid: Some("Guest".into()),
            gateway: None,
            account_id: None,
            ignore: true,
            priority: 5,
        },
    ];
    for (i, name) in ["1020250001", "202401021", "202503085"]
        .into_iter()
        .enumerate()
    {
        s.accounts.push(bitnet_core::AccountInfo {
            id: i.to_string(),
            username: name.into(),
            has_password: true,
        });
        if i > 0 {
            let mut card = s.interfaces[0].clone();
            card.index += i as u32;
            card.id = i.to_string();
            card.name = if i == 1 {
                "Wi-Fi Direct Virtual Adapter for Windows #2"
            } else {
                "USB Ethernet"
            }
            .into();
            card.up = i == 2;
            card.virtual_adapter = i == 1;
            card.alternate_adapter = i == 1;
            if i == 1 {
                card.ipv4.clear();
                card.gateway = None;
            } else {
                card.ipv4 = vec!["10.1.2.4".parse().unwrap()];
            }
            s.interfaces.push(card);
        }
    }
    s.health.checked_at = Some(bitnet_core::now_secs().saturating_sub(65));
    s.health
        .health_probes
        .push(bitnet_core::HealthProbeObservation {
            target: 1,
            expect: bitnet_core::HealthProbeExpectation::AnySuccess,
            outcome: ProbeOutcome::Match,
            status: Some(200),
            body_match: None,
            used_ipv6: Some(false),
            on_selected_interface: Some(true),
            elapsed_ms: 125,
        });
    s.health.dns_probe = Some(bitnet_core::DnsProbeObservation {
        host: "example.test".into(),
        result: bitnet_core::DnsProbeResult::Ok,
        addresses: 1,
        resolved_addresses: vec!["192.0.2.1".parse().unwrap()],
        elapsed_ms: 9,
    });
    s.health.ipv6_probes.push(serde_json::from_value(serde_json::json!({"target":0,"attempted":1,"succeeded":1,"timed_out":false,"elapsed_ms":342})).unwrap());
    app.log_size = Some((s.scope, 223949));
    s.health.internet = Health::Healthy;
    for i in &mut s.interfaces {
        i.dns = vec!["10.0.32.32".parse().unwrap(), "10.0.32.33".parse().unwrap()];
    }
    s.health.dns = Health::Healthy;
    s.health.ipv6 = Health::Healthy;
    s.last_success_at = Some(bitnet_core::now_secs() - 93720);
    s.health.ipv6_checked_at = s.health.checked_at;
    s.health.local_ipv6 = Some("2001:da8:204:1234::1".parse().unwrap());
    let probe = &mut s.health.ipv6_probes[0];
    probe.reported_address = s.health.local_ipv6;
    probe.status = Some(200);
    probe.outcome = Some(ProbeOutcome::Match);
    probe.local_is_v6 = Some(true);
    probe.target = 1;
    s.interfaces[0].ipv6_details.push(Ipv6AddressInfo {
        state: bitnet_core::Ipv6AddressState::Preferred,
        ..Ipv6AddressInfo::unknown(s.health.local_ipv6.unwrap())
    });
    for (kind, elapsed_ms) in [
        (bitnet_core::Ipv6ProbeKind::TestIpv6, 609),
        (bitnet_core::Ipv6ProbeKind::LargePacket, 814),
    ] {
        let mut probe = s.health.ipv6_probes[0].clone();
        probe.kind = kind;
        probe.target = 2;
        probe.elapsed_ms = elapsed_ms;
        s.health.ipv6_probes.push(probe);
    }
    let mut site = s.health.health_probes[0].clone();
    site.target = 2;
    site.status = Some(204);
    site.elapsed_ms = 70;
    s.health.health_probes.push(site);
    let online = s.clone();
    let all_events = app.dashboard.events.clone();
    app.dashboard.show_all = false;
    app.dashboard.events.retain(dashboard::abnormal);
    for (lang, theme) in [(Language::Chinese, "dark"), (Language::English, "light")] {
        app.language = lang;
        let theme = design::theme(theme);
        app.diagnostics = Some(std::sync::Arc::new(
            diagnostics::collect_with_ipv6(Some(online.clone()), app.english(), true, None, None)
                .await,
        ));
        for (page, w, h, variant) in [
            (Page::Dashboard, 320, 262, ""),
            (Page::Dashboard, 860, 480, ""),
            (Page::Dashboard, 860, 480, "Back"),
            (Page::Dashboard, 320, 262, "Back"),
            (Page::Dashboard, 320, 286, ""),
            (Page::Dashboard, 840, 480, ""),
            (Page::Dashboard, 861, 480, ""),
            (Page::Dashboard, 321, 262, ""),
            (Page::Dashboard, 320, 262, "Notice"),
            (Page::Settings, 320, 262, ""),
            (Page::Settings, 320, 262, "Updates"),
            (Page::Settings, 320, 262, "Import"),
            (Page::Service, 320, 262, ""),
            (Page::Status, 320, 262, ""),
            (Page::Status, 320, 262, "Ipv6Top"),
            (Page::Status, 320, 262, "Ipv6End"),
            (Page::Status, 320, 262, "ConnectionEnd"),
            (Page::Settings, 320, 262, "GeneralEnd"),
            (Page::Networks, 320, 262, ""),
            (Page::Accounts, 320, 262, ""),
            (Page::Status, 860, 480, "Ipv6Long"),
            (Page::Status, 840, 600, "Internet"),
            (Page::Status, 840, 600, "Dns"),
            (Page::Status, 840, 600, ""),
            (Page::Status, 850, 600, ""),
            (Page::Status, 851, 600, ""),
            (Page::Status, 852, 600, ""),
            (Page::Logs, 840, 600, ""),
            (Page::Report, 840, 600, ""),
            (Page::Settings, 840, 600, ""),
            (Page::Settings, 860, 600, ""),
            (Page::Settings, 861, 600, ""),
            (Page::Settings, 862, 600, ""),
            (Page::Settings, 863, 600, ""),
            (Page::Accounts, 840, 600, ""),
            (Page::Networks, 840, 600, ""),
            (Page::Service, 840, 286, ""),
            (Page::Service, 860, 480, ""),
            (Page::Service, 900, 286, ""),
            (Page::Diagnostics, 840, 600, ""),
            (Page::Diagnostics, 840, 600, "DiagnosticEvidence"),
            (Page::Diagnostics, 840, 600, "DiagnosticWarning"),
            (Page::Statistics, 840, 600, ""),
            (Page::Health, 840, 600, ""),
            (Page::Usage, 860, 480, ""),
            (Page::Usage, 320, 262, ""),
        ] {
            let notice = variant == "Notice";
            let reverse = notice || variant == "Back";
            let bottom = variant.ends_with("End");
            app.dashboard.compact = w < 400;
            app.page = page;
            app.ipv6_repair.show_evidence =
                matches!(variant, "DiagnosticEvidence" | "DiagnosticWarning");
            if variant == "DiagnosticWarning" {
                let mut failed = online.clone();
                failed.health.internet = Health::Degraded;
                let sites = &mut failed.health.health_probes;
                sites[0].status = None;
                sites[0].outcome = ProbeOutcome::Timeout;
                sites[0].elapsed_ms = 5000;
                sites[1].expect = bitnet_core::HealthProbeExpectation::Status(204);
                sites[1].status = Some(302);
                sites[1].outcome = ProbeOutcome::UnexpectedStatus;
                sites[1].elapsed_ms = 23;
                failed.health.dns_probe.as_mut().unwrap().elapsed_ms = 4;
                app.diagnostics = Some(std::sync::Arc::new(
                    diagnostics::collect_with_ipv6(Some(failed), app.english(), true, None, None)
                        .await,
                ));
            }
            app.notice = notice.then(|| {
                let mut saved = online.settings.clone();
                saved.gui_autostart = true;
                (false, app.settings_saved_notice(&online.settings, &saved))
            });
            let mut renderer = <iced::Renderer as Headless>::new(
                renderer::Settings {
                    font: design::family(),
                    text_size: iced::Pixels(design::get().typography.body),
                    line_height: text::LineHeight::Relative(design::get().typography.line_height),
                    ..Default::default()
                },
                Some("vello-cpu"),
            )
            .await
            .unwrap();
            app.snapshot = Some(online.clone());
            let state = app.snapshot.as_mut().unwrap();
            state.settings.gui_autostart = notice;
            app.draft.settings = state.settings.clone();
            if page == Page::Service {
                state.service = bitnet_core::ServiceStatus {
                    installed: w > 840 || w == 320,
                    running: w == 860 || w == 320,
                    enabled: w == 860 || w == 320,
                    detail: None,
                };
                if w == 860 {
                    state.scope = Scope::System;
                }
            }
            if variant == "Ipv6Long" {
                // Exercise the scrollbar gutter, including a fourth configured check.
                let mut extra = state.health.ipv6_probes[0].clone();
                extra.kind = bitnet_core::Ipv6ProbeKind::DualStack;
                state.health.ipv6_probes.push(extra);
            }
            match (w, h) {
                (320, 286) => {
                    state.accounts.clear();
                    state.session.auth = AuthState::Unknown;
                }
                (840, 480) => {
                    state.health.ipv6 = Health::Unavailable;
                }
                (861, 480) => {
                    state.session.auth = AuthState::Unknown;
                    state.active_binding = None;
                    state.interfaces.clear();
                    state.state = EngineState::Idle;
                }
                (321, 262) => {
                    state.session.auth = AuthState::Unknown;
                    state.state = EngineState::LoggingIn;
                }
                _ => {}
            }
            app.dashboard.back = if reverse { 63 } else { 0 };
            app.ips_revealed = matches!(w, 850 | 852);
            app.health_detail = None;
            if matches!(variant, "Internet" | "Dns") {
                app.health_detail = Some(if variant == "Internet" {
                    HealthDetail::Internet
                } else {
                    HealthDetail::Dns
                });
            }
            if matches!(w, 851 | 852) || variant.starts_with("Ipv6") {
                let _ = app.update(Message::HealthDetail(Some(HealthDetail::Ipv6)));
                assert_eq!(app.health_detail, Some(HealthDetail::Ipv6));
            }
            app.dashboard.logs = all_events.clone();
            if !app.dashboard.show_all {
                app.dashboard.logs.retain(dashboard::abnormal);
            }
            app.dashboard.logs[0].message = app.t(
                "校园网已登录。Microsoft 超时 (5000 ms)。Google 返回 HTTP 302（预期 204，23 ms）。DNS 正常 (4 ms)。IPv6 可用。",
                "Signed in. Microsoft timed out (5000 ms). Google returned HTTP 302 instead of 204 (23 ms). DNS OK (4 ms). IPv6 available."
            ).into();
            app.dashboard.expanded.clear();
            app.toggle_log(0);
            app.settings_tab = match (w, variant) {
                (860, _) => SettingsTab::Checks,
                (861, _) | (_, "Updates") => SettingsTab::Updates,
                (862, _) => SettingsTab::Diagnostics,
                (863, _) | (_, "Import") => SettingsTab::Transfer,
                _ => SettingsTab::General,
            };
            let size = Size::new(w as f32, h as f32);
            app.dashboard.size = Some(size);
            let mut view = app.shell();
            let mut tree = Tree::empty();
            tree.diff(view.as_widget_mut());
            let node =
                view.as_widget_mut()
                    .layout(&mut tree, &renderer, &layout::Limits::new(size, size));
            assert_eq!(node.size(), size);
            if bottom {
                let mut bottom = AddressRows {
                    bottom: true,
                    ..Default::default()
                };
                view.as_widget_mut().operate(
                    &mut tree,
                    Layout::new(&node),
                    &Rectangle::with_size(size),
                    &renderer,
                    &mut bottom,
                );
            }
            let mut messages = iced::advanced::shell::Bus::new();
            view.as_widget_mut().update(
                &mut tree,
                &iced::Event::Window(window::Event::RedrawRequested(Instant::now())),
                Layout::new(&node),
                iced::mouse::Cursor::Unavailable,
                &renderer,
                &mut iced::advanced::Shell::new(
                    &iced::advanced::graphics::core::window::Headless,
                    iced::advanced::shell::Waker::noop(),
                    &mut messages,
                ),
                &Rectangle::with_size(size),
            );
            view.as_widget().draw(
                &tree,
                &mut renderer,
                &theme,
                &renderer::Style {
                    text_color: design::text(&theme),
                },
                Layout::new(&node),
                iced::mouse::Cursor::Unavailable,
                &Rectangle::with_size(size),
            );
            if w == 320 && page != Page::Dashboard {
                let mut geometry = AddressRows::default();
                view.as_widget_mut().operate(
                    &mut tree,
                    Layout::new(&node),
                    &Rectangle::with_size(size),
                    &renderer,
                    &mut geometry,
                );
                if bottom {
                    assert!(geometry.scrolled, "{page:?} {variant}");
                }
                assert!(
                    geometry.horizontal_overflow.iter().all(|v| *v <= 0.5),
                    "{page:?} {lang:?}: {:?}",
                    geometry.horizontal_overflow
                );
            }
            if matches!(variant, "Ipv6Top" | "Ipv6End") && page == Page::Status {
                let mut ui = AddressRows::default();
                view.as_widget_mut().operate(
                    &mut tree,
                    Layout::new(&node),
                    &Rectangle::with_size(size),
                    &renderer,
                    &mut ui,
                );
                let (_, footer) = ui
                    .labels
                    .iter()
                    .find(|(s, _)| {
                        s == app.t(
                            "诊断与修复",
                            if app.compact_dashboard() {
                                "Diagnose"
                            } else {
                                "Diagnose and repair"
                            },
                        )
                    })
                    .expect("IPv6 diagnostic action");
                assert!(
                    footer.height > 10. && footer.y + footer.height < size.height,
                    "{footer:?}"
                );
            }
            if page == Page::Dashboard {
                let mut labels = AddressRows::default();
                view.as_widget_mut().operate(
                    &mut tree,
                    Layout::new(&node),
                    &Rectangle::with_size(size),
                    &renderer,
                    &mut labels,
                );
                for (name, bounds) in &labels.labels {
                    assert!(
                        bounds.x >= -0.5
                            && bounds.y >= -0.5
                            && bounds.x + bounds.width <= size.width + 0.5
                            && bounds.y + bounds.height <= size.height + 0.5
                            && bounds.height > 0.,
                        "{w} {lang:?} {name}: {bounds:?}"
                    );
                }
                if notice {
                    let (_, bounds) = labels
                        .labels
                        .iter()
                        .find(|(s, _)| s.starts_with(app.t("已启用", "Enabled")))
                        .expect("floating notice");
                    assert!(
                        bounds.y > 36. && bounds.y + bounds.height < size.height - 36.,
                        "{bounds:?}"
                    );
                    assert!(labels
                        .labels
                        .iter()
                        .any(|(t, _)| t == app.t("展开看板", "Expand")
                            || t == app.t("收起看板", "Compact")));
                }
                if h == 286 {
                    assert!(!labels.labels.iter().any(|(v, _)| matches!(
                        v.as_str(),
                        "展开看板" | "收起看板" | "Expand" | "Compact"
                    )));
                }
                if !reverse && ((w == 320 && h == 262) || w == 860) {
                    let title = if w == 320 {
                        app.t("展开看板", "Expand")
                    } else {
                        app.t("注销", "Sign out")
                    };
                    let center = labels
                        .labels
                        .iter()
                        .find(|(v, _)| v == title)
                        .unwrap()
                        .1
                        .center();
                    let mut bus = iced::advanced::shell::Bus::new();
                    for event in [
                        iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left),
                        iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left),
                    ] {
                        view.as_widget_mut().update(
                            &mut tree,
                            &iced::Event::Mouse(event),
                            Layout::new(&node),
                            iced::mouse::Cursor::Available(center),
                            &renderer,
                            &mut iced::advanced::Shell::new(
                                &iced::advanced::graphics::core::window::Headless,
                                iced::advanced::shell::Waker::noop(),
                                &mut bus,
                            ),
                            &Rectangle::with_size(size),
                        );
                    }
                    let event = bus.drain().next().unwrap().0;
                    assert!(matches!(
                        (w, event),
                        (320, Message::TogglePanel) | (860, Message::Ask(Confirmation::Logout))
                    ));
                }
            }
            let bytes = renderer.screenshot(
                Size::new(w, h),
                1.,
                if app.english() {
                    Color::WHITE
                } else {
                    Color::from_rgb8(20, 22, 26)
                },
            );
            assert_eq!(bytes.len(), (w * h * 4) as usize);
            let (pixels, remainder) = bytes.as_chunks::<4>();
            assert!(remainder.is_empty());
            assert!(pixels.iter().any(|pixel| pixel != &pixels[0]));
            let verify_window = |image: &[u8], width: u32, scale: f32| {
                let width = width as usize;
                let height = image.len() / (4 * width);
                let alpha = |x: usize, y: usize| image[(y * width + x) * 4 + 3];
                let radius = (10. * scale).ceil() as usize;
                assert_eq!(alpha(0, 0), 0);
                assert_eq!(alpha(radius, 0), 255);
                assert_eq!(alpha(0, radius), 255);
                assert!((0..radius).any(|x| (1..255).contains(&alpha(x, 0))));
                for y in 0..radius {
                    for x in 0..radius {
                        let a = alpha(x, y);
                        assert_eq!(a, alpha(width - 1 - x, y));
                        assert_eq!(a, alpha(x, height - 1 - y));
                        assert_eq!(a, alpha(width - 1 - x, height - 1 - y));
                        assert!(a <= alpha(x + 1, y));
                    }
                }
            };
            verify_window(&bytes, w, 1.);
            if page == Page::Dashboard && w == 320 && h == 262 && !reverse {
                // Bottom and right strokes meet on the same circular arc, clear of the flip icon.
                let px = |x: usize, y: usize| pixels[y * w as usize + x];
                for k in 0..7 {
                    let a = px(313 - k, 255);
                    let b = px(313, 255 - k);
                    assert!(
                        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4),
                        "{k} {a:?} {b:?}"
                    );
                }
            }
            if page == Page::Dashboard && w == 860 {
                let background = if app.english() {
                    Color::WHITE
                } else {
                    Color::from_rgb8(20, 22, 26)
                };
                // Bare buttons paint only their glyphs. Check vertical centering and clear margins.
                for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.] {
                    let width = (w as f32 * scale) as u32;
                    let rgba = renderer.screenshot(
                        Size::new(width, (h as f32 * scale) as u32),
                        scale,
                        background,
                    );
                    verify_window(&rgba, width, scale);
                    let pixels = rgba.as_chunks::<4>().0;
                    let edges = |x: f32| {
                        let x = (x * scale) as usize;
                        let px = |y: usize| pixels[y * width as usize + x];
                        let ys = (0..(35. * scale) as usize)
                            .filter(|y| {
                                (x - 7..=x + 7).any(|i| pixels[*y * width as usize + i] != px(0))
                            })
                            .collect::<Vec<_>>();
                        (*ys.first().unwrap(), *ys.last().unwrap())
                    };
                    let centers = if app.english() {
                        [632., 694., 774., 832.]
                    } else {
                        [658., 720., 789., 834.]
                    };
                    for center in centers {
                        let (top, bottom) = edges(center);
                        assert!(
                            top as f32 >= 4. * scale
                                && (bottom as f32) <= 32. * scale
                                && (((top + bottom) as f32 / scale) * 0.5 - 18.).abs() < 4.5,
                            "{scale}x, {lang:?}, x={center}, {top}..{bottom}"
                        );
                    }
                }
                renderer.project_region(
                    Rectangle {
                        x: 276.,
                        y: 43.,
                        width: 308.,
                        height: 213.,
                    },
                    0.5,
                );
                let flipped = renderer.screenshot(Size::new(w, h), 1., background);
                verify_window(&flipped, w, 1.);
                let at = |x: usize, y: usize| 4 * (y * w as usize + x);
                for y in 43..255 {
                    let side = at(0, y)..at(276, y);
                    assert_eq!(bytes[side.clone()], flipped[side]);
                    let blank = at(276, y)..at(353, y);
                    assert!(flipped[blank]
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .all(|pixel| pixel == &background.into_rgba8()));
                }
            }
            if std::env::var_os("BITNET_UI_SNAPSHOTS").is_some() {
                let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../.local/ui030/live");
                std::fs::create_dir_all(&dir).unwrap();
                let name = if variant.is_empty() {
                    format!("{page:?}")
                } else {
                    variant.to_owned()
                };
                std::fs::write(dir.join(format!("{name}-{lang:?}-{w}-{h}.rgba")), bytes).unwrap();
            }
        }
    }
}

#[test]
fn age_and_duration_units() {
    assert_eq!(relative_age(3599, false), "59 分钟前");
    assert_eq!(relative_age(3600, false), "1 小时前");
    assert_eq!(relative_age(10606 * 60, false), "7 天前");
    assert_eq!(relative_age(86400, true), "1 day ago");
    assert_eq!(format_duration(363 * 3600 + 19 * 60), "15d3h19m");
}

#[test]
fn history_cursor_keeps_lookahead_for_the_next_batch() {
    let mut app = crate::tests::login_fixture();
    let _ = app.update(Message::Navigate(Page::Logs));
    assert_eq!(app.page, Page::Logs);
    let events = (1..=31)
        .rev()
        .map(|id| bitnet_core::HistoryEvent {
            id,
            at: 0,
            kind: "login_success".into(),
            message: String::new(),
            account: None,
            duration_ms: None,
            details: None,
        })
        .collect();
    assert!(!app.busy);
    let _ = app.update(Message::PanelRead(
        app.request_epoch,
        app.snapshot.as_ref().unwrap().scope,
        crate::dashboard::PanelRead::LogPage {
            before: None,
            rows: Some(events),
        },
    ));
    assert_eq!(app.dashboard.logs.last().unwrap().id, 2);
    assert!(app.dashboard.more_logs);
    for id in [31, 30, 31] {
        let _ = app.update(Message::ExpandLog(id));
    }
    assert_eq!(
        app.dashboard.expanded.keys().copied().collect::<Vec<_>>(),
        vec![30]
    );
}

#[tokio::test]
async fn log_pagination_keeps_widget_state_across_last_page() {
    let renderer =
        <iced::Renderer as Headless>::new(renderer::Settings::default(), Some("vello-cpu"))
            .await
            .unwrap();
    let mut app = crate::tests::login_fixture();
    app.page = Page::Logs;
    let entry = |id| bitnet_core::HistoryEvent {
        id,
        at: 100,
        kind: "health_degraded".into(),
        message: "sample".into(),
        account: None,
        duration_ms: Some(50),
        details: Some(serde_json::json!({"test_field":"sample result", "total":2})),
    };
    let mut tree = Tree::empty();
    let mut render = |app: &App| {
        let mut view = app.logs_view();
        tree.diff(view.as_widget_mut());
        let _ = view.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, Size::new(512., 500.)),
        );
    };
    render(&app);
    app.dashboard.more_logs = true;
    app.dashboard.logs.extend((51..=100).rev().map(entry));
    render(&app);
    app.toggle_log(100);
    render(&app);
    app.dashboard.logs.insert(0, entry(101));
    render(&app);
    app.dashboard.logs.extend((2..=50).rev().map(entry));
    render(&app);
    app.dashboard.logs.push(entry(1));
    app.dashboard.more_logs = false;
    render(&app);
    app.dashboard.logs.clear();
    app.dashboard.expanded.clear();
    render(&app);
}

#[tokio::test]
async fn log_export_actions_fit_on_settings_side() {
    let renderer =
        <iced::Renderer as Headless>::new(renderer::Settings::default(), Some("vello-cpu"))
            .await
            .unwrap();
    let mut app = crate::tests::login_fixture();
    app.snapshot.as_mut().unwrap().session.auth = AuthState::Authenticated;
    for language in [Language::Chinese, Language::English] {
        app.language = language;
        app.dashboard.back = 63;
        app.dashboard.compact = false;
        for page in [Page::Dashboard, Page::Settings, Page::Logs] {
            app.page = page;
            app.settings_tab = SettingsTab::Diagnostics;
            let size = Size::new(860., 480.);
            app.dashboard.size = Some(size);
            let bounds = Rectangle::with_size(size);
            let mut view = app.shell();
            let mut tree = Tree::empty();
            tree.diff(view.as_widget_mut());
            let node =
                view.as_widget_mut()
                    .layout(&mut tree, &renderer, &layout::Limits::new(size, size));
            let mut geometry = AddressRows::default();
            view.as_widget_mut().operate(
                &mut tree,
                Layout::new(&node),
                &bounds,
                &renderer,
                &mut geometry,
            );
            for label in if page == Page::Dashboard {
                [
                    app.t("日志设置", "Log settings"),
                    app.t("软件日志", "Software log"),
                ]
            } else if page == Page::Logs {
                [
                    app.t("导出全部事件", "Export all events"),
                    app.t("打开日志文件夹", "Open log folder"),
                ]
            } else {
                [
                    app.t("导出全部事件", "Export all events"),
                    app.t("打开日志目录", "Open log folder"),
                ]
            } {
                let (_, rect) = geometry
                    .labels
                    .iter()
                    .rev()
                    .find(|(text, rect)| {
                        text == label && (page != Page::Dashboard || rect.y > size.height / 2.)
                    })
                    .unwrap_or_else(|| panic!("missing {label}, {page:?}: {:?}", geometry.labels));
                assert!(
                    rect.x >= 0.
                        && rect.y >= 0.
                        && rect.x + rect.width <= size.width
                        && rect.y + rect.height <= size.height,
                    "{label}: {rect:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn log_modal_mask_does_not_start_window_drag() {
    let renderer =
        <iced::Renderer as Headless>::new(renderer::Settings::default(), Some("vello-cpu"))
            .await
            .unwrap();
    let mut app = crate::tests::login_fixture();
    app.dashboard.size = Some(Size::new(860., 480.));
    let mut tree = Tree::empty();
    for page in [Page::Dashboard, Page::Logs, Page::Dashboard, Page::Logs] {
        app.page = page;
        let mut view = app.shell();
        tree.diff(view.as_widget_mut());
        let size = Size::new(860., 480.);
        let bounds = Rectangle::with_size(size);
        let node =
            view.as_widget_mut()
                .layout(&mut tree, &renderer, &layout::Limits::new(size, size));
        if page == Page::Logs {
            for event in [
                iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)),
                iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                    iced::mouse::Button::Left,
                )),
            ] {
                let mut bus = iced::advanced::shell::Bus::new();
                let mut shell = iced::advanced::Shell::new(
                    &iced::advanced::graphics::core::window::Headless,
                    iced::advanced::shell::Waker::noop(),
                    &mut bus,
                );
                view.as_widget_mut().update(
                    &mut tree,
                    &event,
                    Layout::new(&node),
                    iced::mouse::Cursor::Available(iced::Point::new(30., 60.)),
                    &renderer,
                    &mut shell,
                    &bounds,
                );
                assert!(!bus.drain().any(|(msg, _)| matches!(msg, Message::Drag)));
            }
        }
    }
}

#[tokio::test]
async fn log_detail_drag_copy_and_live_insert_preserve_selection() {
    use iced::{keyboard, mouse, Point};
    let renderer =
        <iced::Renderer as Headless>::new(renderer::Settings::default(), Some("vello-cpu"))
            .await
            .unwrap();
    let mut app = crate::tests::login_fixture();
    app.page = Page::Logs;
    let entry = |id| bitnet_core::HistoryEvent {
        id,
        at: 100,
        kind: "health_degraded".into(),
        message: "sample".into(),
        account: None,
        duration_ms: Some(50),
        details: Some(serde_json::json!({"test_field":"sample result", "total":2})),
    };
    app.dashboard.logs.push(entry(9));
    app.toggle_log(9);
    let mut tree = Tree::empty();
    let bounds = Rectangle::with_size(Size::new(512., 500.));
    let mut dispatch = |app: &mut App, event: iced::Event, cursor: Point| {
        let mut view = app.logs_view();
        tree.diff(view.as_widget_mut());
        let node = view.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, bounds.size()),
        );
        let mut labels = AddressRows::default();
        view.as_widget_mut().operate(
            &mut tree,
            Layout::new(&node),
            &bounds,
            &renderer,
            &mut labels,
        );
        let mut bus = iced::advanced::shell::Bus::new();
        let mut shell = iced::advanced::Shell::new(
            &iced::advanced::graphics::core::window::Headless,
            iced::advanced::shell::Waker::noop(),
            &mut bus,
        );
        view.as_widget_mut().update(
            &mut tree,
            &event,
            Layout::new(&node),
            mouse::Cursor::Available(cursor),
            &renderer,
            &mut shell,
            &bounds,
        );
        let clipboard = shell.clipboard_mut().write.take();
        drop(view);
        for (msg, _) in bus.drain() {
            let _ = app.update(msg);
        }
        (labels.labels, clipboard)
    };
    let down = iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    let up = iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
    let (labels, _) = dispatch(
        &mut app,
        iced::Event::Window(window::Event::RedrawRequested(Instant::now())),
        Point::ORIGIN,
    );
    let button = labels.iter().find(|(s, _)| s.contains("JSON")).unwrap().1;
    let start = Point::new(9., button.y + button.height + 29.);
    let end = Point::new(118., start.y + 18.);
    dispatch(&mut app, down.clone(), start);
    dispatch(
        &mut app,
        iced::Event::Mouse(mouse::Event::CursorMoved { position: end }),
        end,
    );
    dispatch(&mut app, up.clone(), end);
    let json = || app.dashboard.expanded[&9].json.as_ref().unwrap();
    let selected = json().selection().unwrap();
    let original = json().text();
    assert!(!selected.is_empty() && selected.len() < original.len());
    let _ = app.update(Message::NewLogs(
        app.request_epoch,
        app.dashboard.history_generation,
        Scope::User,
        Some(vec![entry(10)]),
    ));
    assert_eq!(app.dashboard.logs[0].id, 10);
    let copy = iced::Event::Keyboard(keyboard::Event::KeyPressed {
        key: keyboard::Key::Character("c".into()),
        modified_key: keyboard::Key::Character("c".into()),
        physical_key: keyboard::key::Physical::Code(keyboard::key::Code::KeyC),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::COMMAND,
        text: None,
        repeat: false,
    });
    let (labels, clipboard) = dispatch(&mut app, copy, end);
    assert!(matches!(clipboard, Some(iced::clipboard::Content::Text(s)) if s == selected));
    let _ = app.update(Message::SelectLog(
        9,
        crate::dashboard::LogField::Json,
        text_editor::Action::Edit(text_editor::Edit::Insert('x')),
    ));
    assert_eq!(
        app.dashboard.expanded[&9].json.as_ref().unwrap().text(),
        original
    );
    assert_eq!(app.update(Message::CopyLogJson(9)).units(), 1);
    let bar = labels
        .iter()
        .rfind(|(s, _)| s == "外网检测未通过")
        .unwrap()
        .1
        .center();
    dispatch(&mut app, down, bar);
    dispatch(&mut app, up, bar);
    assert!(app.dashboard.expanded.is_empty());
}

#[test]
fn masks_cover_the_full_address_family() {
    assert_eq!(masked_address(false), "•".repeat(15));
    assert_eq!(masked_address(true), "•".repeat(39));
    assert_eq!(content_font("校园认证 | 10.1.2.3"), design::family());
    assert_eq!(content_font("10.1.2.3"), Font::MONOSPACE);
}

#[test]
fn log_push_merges_latest_and_ignores_stale_readers() {
    let mut app = crate::tests::login_fixture();
    app.page = Page::Logs;
    let scope = app.snapshot.as_ref().unwrap().scope;
    app.dashboard.show_all = true;
    let batch = |epoch| {
        Message::NewLogs(
            epoch,
            0,
            scope,
            Some(
                (1..=3)
                    .map(|id| bitnet_core::HistoryEvent {
                        id,
                        at: 0,
                        kind: "login_success".into(),
                        message: String::new(),
                        account: None,
                        duration_ms: None,
                        details: None,
                    })
                    .collect(),
            ),
        )
    };
    let epoch = app.request_epoch;
    let _ = app.update(batch(epoch.wrapping_add(1)));
    assert!(app.dashboard.logs.is_empty());
    let _ = app.update(batch(epoch));
    let _ = app.update(batch(epoch));
    assert_eq!(
        app.dashboard.logs.iter().map(|e| e.id).collect::<Vec<_>>(),
        vec![3, 2, 1]
    );
}

#[test]
fn request_failure_preserves_the_http_phase() {
    let mut app = crate::tests::login_fixture();
    app.language = Language::Chinese;
    assert_eq!(
        app.probe_outcome(ProbeOutcome::RequestFailed, Some(200)),
        "响应读取失败"
    );
    assert_eq!(
        app.probe_outcome(ProbeOutcome::RequestFailed, None),
        "连接失败"
    );
}

#[test]
fn destructive_buttons_keep_a_transparent_background() {
    for name in ["light", "dark"] {
        let theme = design::theme(name);
        for status in [
            button::Status::Active,
            button::Status::Hovered,
            button::Status::Pressed,
            button::Status::Disabled,
        ] {
            let style = design::danger_outline(&theme, status);
            assert!(style.background.is_none());
            assert!(style.border.width >= 1.);
            assert!(style.border.color.r > style.border.color.g);
            assert!(style.text_color.r > style.text_color.g);
        }
    }
}
