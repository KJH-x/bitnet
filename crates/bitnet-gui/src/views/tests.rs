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
    let renderer =
        <iced::Renderer as Headless>::new(renderer::Settings::default(), Some("vello-cpu"))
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
            let mut view = app.shell();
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
                assert_eq!(viewport.intersection(bounds), Some(*bounds));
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
    s.session.username = Some("202612345678901234567890".into());
    s.state = EngineState::Online;
    s.session.bytes_used = Some(11400000000);
    s.session.online_seconds = Some(153000);
    s.session.balance = Some(36.5);
    s.settings.selected_account = Some("0".into());
    s.network_trusted = true;
    s.settings.automatic = true;
    for (i, name) in ["202612345678901234567890", "202401021", "202503085"]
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
    s.health.internet = Health::Healthy;
    s.health.dns = Health::Healthy;
    s.health.ipv6 = Health::Healthy;
    let online = s.clone();
    for (lang, theme) in [(Language::Chinese, "dark"), (Language::English, "light")] {
        app.language = lang;
        let theme = design::theme(theme);
        for (page, w, h) in [
            (Page::Dashboard, 320, 224),
            (Page::Dashboard, 860, 480),
            (Page::Dashboard, 320, 286),
            (Page::Dashboard, 840, 480),
            (Page::Dashboard, 861, 480),
            (Page::Dashboard, 321, 224),
            (Page::Status, 840, 600),
            (Page::Settings, 840, 600),
            (Page::Accounts, 840, 600),
            (Page::Networks, 840, 600),
            (Page::Service, 840, 600),
            (Page::Diagnostics, 840, 600),
            (Page::Statistics, 840, 600),
            (Page::Health, 840, 600),
        ] {
            let mut renderer =
                <iced::Renderer as Headless>::new(renderer::Settings::default(), Some("vello-cpu"))
                    .await
                    .unwrap();
            app.snapshot = Some(online.clone());
            let state = app.snapshot.as_mut().unwrap();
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
                (321, 224) => {
                    state.session.auth = AuthState::Unknown;
                    state.state = EngineState::LoggingIn;
                }
                _ => {}
            }
            app.dashboard.compact = w < 400;
            app.page = page;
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
                if w == 320 && h == 224 || w == 860 {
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
            if std::env::var_os("BITNET_UI_SNAPSHOTS").is_some() {
                let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../.local/ui030/live");
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join(format!("{page:?}-{lang:?}-{w}-{h}.rgba")), bytes).unwrap();
            }
        }
    }
}
