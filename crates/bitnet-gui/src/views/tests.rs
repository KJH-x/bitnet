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

    fn scrollable(
        &mut self,
        _: Option<&Id>,
        bounds: Rectangle,
        _: Size,
        _: iced::Vector,
        _: &mut dyn Scrollable,
    ) {
        self.scrollables.push(bounds);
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
        ..Statistics::default()
    });
    for (id, kind) in [
        "login_success",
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
    s.settings.selected_account = Some("0".into());
    s.network_trusted = true;
    s.capabilities.push("network_permissions".into());
    s.capabilities.push("clear_logs".into());
    s.connection_ipv6.status = LocalIpv6Status::Normal;
    s.connection_ipv6.addresses = ["2001:db8::1", "2001:db8::2"]
        .iter()
        .map(|ip| Ipv6AddressInfo::unknown(ip.parse().unwrap()))
        .collect();
    s.app_version = bitnet_core::APP_VERSION.to_string();
    s.settings.automatic = true;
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
            card.up = false;
            s.interfaces.push(card);
        }
    }
    s.health.checked_at = Some(bitnet_core::now_secs().saturating_sub(65));
    s.health
        .health_probes
        .push(bitnet_core::HealthProbeObservation {
            target: 0,
            expect: bitnet_core::HealthProbeExpectation::AnySuccess,
            outcome: ProbeOutcome::Match,
            status: Some(204),
            body_match: None,
            used_ipv6: Some(false),
            on_selected_interface: Some(true),
            elapsed_ms: 125,
        });
    s.health.dns_probe = Some(bitnet_core::DnsProbeObservation {
        host: "example.test".into(),
        result: bitnet_core::DnsProbeResult::Ok,
        addresses: 1,
        resolved_addresses: vec![],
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
    let online = s.clone();
    for (lang, theme) in [(Language::Chinese, "dark"), (Language::English, "light")] {
        app.language = lang;
        let theme = design::theme(theme);
        app.diagnostics = Some(std::sync::Arc::new(
            diagnostics::collect_with_ipv6(Some(online.clone()), app.english(), true, None, None)
                .await,
        ));
        for (page, width, h) in [
            (Page::Dashboard, 320, 262),
            (Page::Dashboard, 860, 480),
            (Page::Dashboard, 862, 480),
            (Page::Dashboard, 322, 262),
            (Page::Dashboard, 320, 286),
            (Page::Dashboard, 840, 480),
            (Page::Dashboard, 861, 480),
            (Page::Dashboard, 321, 262),
            (Page::Status, 840, 600),
            (Page::Status, 850, 600),
            (Page::Status, 851, 600),
            (Page::Status, 852, 600),
            (Page::Logs, 840, 600),
            (Page::Report, 840, 600),
            (Page::Settings, 840, 600),
            (Page::Settings, 860, 600),
            (Page::Settings, 861, 600),
            (Page::Settings, 862, 600),
            (Page::Settings, 863, 600),
            (Page::Accounts, 840, 600),
            (Page::Networks, 840, 600),
            (Page::Service, 840, 286),
            (Page::Service, 860, 480),
            (Page::Service, 900, 286),
            (Page::Diagnostics, 840, 600),
            (Page::Statistics, 840, 600),
            (Page::Health, 840, 600),
        ] {
            let reverse = page == Page::Dashboard && matches!(width, 862 | 322);
            let w = if reverse { width - 2 } else { width };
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
            if page == Page::Service {
                state.service = bitnet_core::ServiceStatus {
                    installed: w > 840,
                    running: w == 860,
                    enabled: w == 860,
                    detail: None,
                };
                if w == 860 {
                    state.scope = Scope::System;
                }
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
            app.dashboard.compact = w < 400;
            app.dashboard.back = if reverse { 63 } else { 0 };
            app.page = page;
            app.ips_revealed = matches!(w, 850 | 852);
            app.health_detail = None;
            if matches!(w, 851 | 852) {
                let _ = app.update(Message::HealthDetail(Some(HealthDetail::Ipv6)));
                assert_eq!(app.health_detail, Some(HealthDetail::Ipv6));
            }
            app.dashboard.logs = app.dashboard.events.clone();
            app.dashboard.expanded.insert(0);
            app.settings_tab = match w {
                860 => SettingsTab::Checks,
                861 => SettingsTab::Updates,
                862 => SettingsTab::Diagnostics,
                863 => SettingsTab::Transfer,
                _ => SettingsTab::General,
            };
            let size = Size::new(w as f32, h as f32);
            let mut view = app.shell();
            let mut tree = Tree::empty();
            tree.diff(view.as_widget_mut());
            let node =
                view.as_widget_mut()
                    .layout(&mut tree, &renderer, &layout::Limits::new(size, size));
            assert_eq!(node.size(), size);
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
                if h == 286 {
                    assert!(!labels.labels.iter().any(|(v, _)| matches!(
                        v.as_str(),
                        "看板" | "收起看板" | "Expand" | "Compact"
                    )));
                }
                if !reverse && ((w == 320 && h == 262) || w == 860) {
                    let title = if w == 320 {
                        app.t("看板", "Expand")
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
            if page == Page::Dashboard && w == 860 {
                let background = if app.english() {
                    Color::WHITE
                } else {
                    Color::from_rgb8(20, 22, 26)
                };
                // Measure the actual painted top and bottom edges, including the eye.
                for scale in [1.0_f32, 1.25, 1.5, 2.] {
                    let width = (w as f32 * scale) as u32;
                    let rgba = renderer.screenshot(
                        Size::new(width, (h as f32 * scale) as u32),
                        scale,
                        background,
                    );
                    let pixels = rgba.as_chunks::<4>().0;
                    let edges = |x: f32| {
                        let x = (x * scale) as usize;
                        let px = |y: usize| pixels[y * width as usize + x];
                        let ys = (0..(35. * scale) as usize)
                            .filter(|y| px(*y) != px(0))
                            .collect::<Vec<_>>();
                        (*ys.first().unwrap(), *ys.last().unwrap())
                    };
                    let centers = if app.english() {
                        [656., 708., 778., 832.]
                    } else {
                        [682., 732., 789., 834.]
                    };
                    let reference = edges(centers[3]);
                    for center in centers {
                        assert_eq!(edges(center), reference, "{scale}x, {lang:?}, x={center}");
                    }
                }
                renderer.project_region(
                    Rectangle {
                        x: 276.,
                        y: 43.,
                        width: 308.,
                        height: 212.5,
                    },
                    0.5,
                );
                let flipped = renderer.screenshot(Size::new(w, h), 1., background);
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
                let name = if reverse {
                    "Back".to_owned()
                } else {
                    format!("{page:?}")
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
    let _ = app.update(Message::Completed(Ok(ReplyData::History(events))));
    assert_eq!(app.dashboard.logs.last().unwrap().id, 2);
    assert!(app.dashboard.more_logs);
    for id in [31, 30, 31] {
        let _ = app.update(Message::ExpandLog(id));
    }
    assert_eq!(
        app.dashboard.expanded.iter().copied().collect::<Vec<_>>(),
        vec![30]
    );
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
    let batch = |epoch| {
        Message::NewLogs(
            epoch,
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
