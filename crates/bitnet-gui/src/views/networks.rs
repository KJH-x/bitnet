use super::*;
use bitnet_core::{NetworkInterface, NetworkRule};
use bitnet_runtime::engine::fingerprint_for;
use iced::widget::{column, mouse_area, row, tooltip};
use std::time::Duration;

/// Measure the unwrapped name with the same face and shaping as its label.
/// A short adapter name must not cover the adjacent SSID on hover.
pub(super) fn adapter_name(
    name: &str,
    width: f32,
    font: Font,
    size: f32,
) -> Element<'static, Message> {
    use iced::advanced::text::{self as paragraph, Paragraph};
    type Para = <iced::Renderer as paragraph::Renderer>::Paragraph;
    let natural = Para::with_text(paragraph::Text {
        content: name,
        bounds: Size::INFINITE,
        size: iced::Pixels(size),
        font,
        line_height: paragraph::LineHeight::default(),
        align_x: paragraph::Alignment::Left,
        align_y: alignment::Vertical::Center,
        shaping: paragraph::Shaping::default(),
        wrapping: paragraph::Wrapping::None,
        ellipsis: paragraph::Ellipsis::None,
        hint_factor: None,
    })
    .min_width();
    let label = text(name.to_owned())
        .font(font)
        .size(size)
        .style(design::text_style(design::text))
        .width(Length::Fixed(width))
        .wrapping(text::Wrapping::None)
        .ellipsis(text::Ellipsis::End);
    if natural <= width {
        return label.into();
    }
    tooltip(
        label,
        container(text(name.to_owned()).size(design::get().typography.meta)).padding(5),
        tooltip::Position::Top,
    )
    .gap(design::get().space.xs)
    .delay(Duration::from_millis(250))
    .style(design::panel)
    .into()
}

struct AdapterRow<'a> {
    interface: &'a NetworkInterface,
    ssid: Option<&'a str>,
    connected: bool,
    historical: bool,
    pinned: bool,
    active: bool,
    permission: Option<bool>,
}

pub(super) fn adapter_tier(interface: &NetworkInterface) -> u8 {
    let mut addresses = interface.ipv4.iter().chain(interface.gateway.iter());
    if addresses.clone().any(|ip| ip.octets()[0] == 10) {
        0
    } else if addresses.any(|ip| ip.octets()[..2] == [192, 168]) {
        1
    } else {
        2
    }
}

fn observed_permission(
    snapshot: &Snapshot,
    interface: &NetworkInterface,
    active: bool,
) -> Option<bool> {
    let binding = if active {
        snapshot.active_binding.clone()
    } else {
        interface.binding()
    };
    let active_trust = (active && snapshot.network_trusted).then_some(true);
    let Some(fingerprint) = binding
        .and_then(|binding| fingerprint_for(&snapshot.settings.gateway, interface, &binding))
    else {
        return active_trust;
    };
    snapshot
        .settings
        .network_permissions
        .iter()
        .find(|record| record.fingerprint == fingerprint)
        .map(|record| record.allowed)
        .or_else(|| {
            snapshot
                .settings
                .trusted_networks
                .contains(&fingerprint)
                .then_some(true)
        })
        .or(active_trust)
}

fn adapter_rows(snapshot: &Snapshot, show_alternates: bool) -> Vec<AdapterRow<'_>> {
    let settings = &snapshot.settings;
    let mut rows = Vec::new();
    for interface in &snapshot.interfaces {
        if !show_alternates && optional_adapter(snapshot, interface) {
            continue;
        }
        let pinned_adapter = settings.interface_id.as_deref() == Some(interface.id.as_str());
        let pinned_ssid = settings
            .interface_ssid
            .as_deref()
            .filter(|_| pinned_adapter);
        let observed_ssid = interface.ssid.as_deref().filter(|_| interface.wireless);
        let active = interface.up
            && snapshot.active_binding.as_ref().is_some_and(|binding| {
                binding.interface_id == interface.id && binding.interface_index == interface.index
            });
        let historical = |ssid| {
            settings.network_permissions.iter().rev().find(|record| {
                record.interface_id == interface.id && record.ssid.as_deref() == ssid
            })
        };
        rows.push(AdapterRow {
            interface,
            ssid: observed_ssid,
            connected: interface.up,
            historical: false,
            pinned: pinned_adapter && pinned_ssid.is_none_or(|ssid| Some(ssid) == observed_ssid),
            active,
            permission: if interface.up {
                observed_permission(snapshot, interface, active)
            } else {
                historical(observed_ssid).map(|record| record.allowed)
            },
        });
        if !interface.wireless {
            continue;
        }
        let mut listed = std::collections::HashSet::new();
        listed.extend(observed_ssid);
        let remembered = settings
            .network_permissions
            .iter()
            .rev()
            .filter(|record| record.interface_id == interface.id)
            .filter_map(|record| record.ssid.as_deref());
        for ssid in pinned_ssid.into_iter().chain(remembered) {
            if listed.insert(ssid) {
                rows.push(AdapterRow {
                    interface,
                    ssid: Some(ssid),
                    connected: false,
                    historical: true,
                    pinned: pinned_ssid == Some(ssid),
                    active: false,
                    permission: historical(Some(ssid)).map(|record| record.allowed),
                });
            }
        }
    }
    rows.sort_by_key(|row| {
        (
            !row.pinned,
            !row.active,
            is_alternate_adapter(row.interface),
            !row.connected,
            adapter_tier(row.interface),
            row.interface.index,
            row.historical,
        )
    });
    rows
}

fn adapter_capacity(height: f32) -> usize {
    let d = design::get();
    let row_height = d.networks.row_pad_y * 2.0 + 22.0;
    let maximum_section_heads = 4.0;
    let section_head_height = d.space.md * 2.0 + d.typography.meta + 4.0;
    let reserved = 198.0
        + if d.networks.group_by_kind {
            maximum_section_heads * section_head_height
        } else {
            0.0
        };
    page_capacity(height, reserved, row_height, 12)
}

fn fitted_text<'a>(value: impl ToString, size: f32) -> Element<'a, Message> {
    container(
        text(value.to_string())
            .size(size)
            .width(Length::Fill)
            .wrapping(text::Wrapping::None)
            .ellipsis(text::Ellipsis::End),
    )
    .width(Length::Fill)
    .clip(true)
    .into()
}

pub(super) fn section_label(section: NetworkSection, english: bool) -> &'static str {
    match (section, english) {
        (NetworkSection::Adapters, false) => "选择网卡",
        (NetworkSection::Adapters, true) => "Select adapter",
        (NetworkSection::Profiles, false) => "管理认证环境",
        (NetworkSection::Profiles, true) => "Manage profiles",
        (NetworkSection::Rules, false) => "管理网络规则",
        (NetworkSection::Rules, true) => "Edit rules",
        (NetworkSection::RuleEditor, false) => "规则编辑",
        (NetworkSection::RuleEditor, true) => "Edit rule",
        (NetworkSection::Ipv6, false) => "IPv6 管理",
        (NetworkSection::Ipv6, true) => "IPv6 management",
    }
}

pub(super) fn is_loopback(i: &bitnet_core::NetworkInterface) -> bool {
    let name = i.name.trim().to_ascii_lowercase();
    let only_local = (!i.ipv4.is_empty() || !i.ipv6.is_empty())
        && i.ipv4.iter().all(|ip| ip.is_loopback())
        && i.ipv6.iter().all(|ip| ip.is_loopback());
    only_local
        || matches!(name.as_str(), "lo" | "lo0" | "loopback")
        || name.starts_with("loopback pseudo-interface")
        || name.starts_with("环回伪接口")
}
fn section_row<'a>(label: &'a str) -> Element<'a, Message> {
    let d = design::get();
    container(
        text(label)
            .size(d.typography.meta)
            .style(design::text_style(design::muted)),
    )
    .width(Length::Fill)
    .padding([d.space.md, d.space.md])
    .style(design::tint(design::muted, 0.06))
    .into()
}

fn column_label<'a>(label: &'a str, width: f32) -> Element<'a, Message> {
    let d = design::get();
    let cell = text(label)
        .size(d.typography.meta)
        .style(design::text_style(design::muted));
    if width > 0.0 {
        container(cell)
            .width(Length::Fixed(width))
            .align_x(alignment::Horizontal::Center)
            .into()
    } else {
        container(cell).width(Length::Fill).into()
    }
}

fn column_label_start<'a>(label: &'a str, width: f32) -> Element<'a, Message> {
    let d = design::get();
    container(
        text(label)
            .size(d.typography.meta)
            .style(design::text_style(design::muted)),
    )
    .width(Length::Fixed(width))
    .align_x(alignment::Horizontal::Left)
    .into()
}

impl App {
    pub(super) fn networks_workspace(&self, size: Size) -> Element<'_, Message> {
        match self.network_section {
            NetworkSection::Adapters => self.adapter_page(size),
            NetworkSection::Profiles => self.profile_page(size),
            NetworkSection::Rules => self.rule_page(size),
            NetworkSection::RuleEditor => self.rule_editor(size.width),
            NetworkSection::Ipv6 => self.ipv6_page(size),
        }
    }

    pub(super) fn adapter_tools(&self, height: f32) -> Element<'_, Message> {
        let mut tools = row![].spacing(6).align_y(alignment::Vertical::Center);
        if !self.compact_dashboard() {
            if let Some(toggle) = self.alternate_adapter_toggle(adapter_capacity(height)) {
                tools = tools.push(toggle);
            }
        }
        tools.push(super::ips_eye_button(self.ips_revealed)).into()
    }

    pub(crate) fn toggle_alternate_adapters(&mut self, capacity: usize) {
        self.alternate_adapters = !self.alternate_adapters;
        if !self.alternate_adapters {
            self.network_offset = self.primary_adapter_offset;
            return;
        }
        self.primary_adapter_offset = self.network_offset;
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        // Page by rendered rows: one WLAN adapter may have several remembered SSIDs.
        let rows = adapter_rows(snapshot, true);
        let newly_visible = |row: &AdapterRow<'_>| optional_adapter(snapshot, row.interface);
        let current = page_window(rows.len(), self.network_offset, capacity);
        if !rows[current].iter().any(newly_visible) {
            if let Some(first) = rows.iter().position(newly_visible) {
                self.network_offset = page_window(rows.len(), first, capacity).start;
            }
        }
    }

    fn alternate_adapter_toggle(&self, capacity: usize) -> Option<Element<'_, Message>> {
        let snapshot = self.snapshot.as_ref()?;
        let count = alternate_count(snapshot);
        let label = if self.alternate_adapters {
            self.t("隐藏备选网卡", "Hide other adapters")
        } else {
            self.t("显示备选网卡", "Show other adapters")
        };
        (count > 0).then(|| {
            button(
                text(format!("{label} ({count})"))
                    .size(12)
                    .height(Length::Fill)
                    .align_y(alignment::Vertical::Center),
            )
            .on_press(Message::ToggleAlternateAdapters(capacity))
            .height(super::TOOLBAR_HEIGHT)
            .padding([0, 12])
            .style(design::bare_button)
            .into()
        })
    }

    fn network_columns(&self, width: f32) -> (f32, f32, f32) {
        if self.english() && width < 700.0 {
            (76.0, 60.0, 86.0)
        } else if self.english() {
            (76.0, 72.0, 98.0)
        } else {
            (64.0, 44.0, 64.0)
        }
    }

    fn trust_column_width(&self) -> f32 {
        if self.english() {
            76.0
        } else {
            56.0
        }
    }

    fn adapter_page(&self, size: Size) -> Element<'_, Message> {
        let d = design::get();
        let Some(snapshot) = &self.snapshot else {
            return card(text(self.t("尚未连接后台", "Engine disconnected"))).into();
        };
        let widths = self.network_columns(size.width);
        let (use_width, type_width, state_width) = widths;
        let name_width = (size.width
            - 2.0 * (d.card.pad + d.space.md)
            - 5.0 * d.space.sm
            - use_width
            - type_width
            - state_width
            - d.networks.dns_width
            - self.trust_column_width())
        .clamp(160.0, 380.0);
        let header = row![
            button(
                container(text(self.t("信任", "Trust")).size(d.typography.meta))
                    .center_x(Length::Fill)
            )
            .width(self.trust_column_width())
            .padding([1, 0])
            .on_press_maybe(
                (!self.enabling_automatic && !self.busy)
                    .then_some(Message::EditSetting(SettingsTab::Trust))
            )
            .style(design::bare_button),
            column_label(self.t("类型", "Type"), type_width),
            column_label(self.t("状态", "State"), state_width),
            column_label_start(self.t("网卡", "Adapter"), name_width),
            column_label("DNS", d.networks.dns_width),
            column_label(self.t("选择", "Select"), use_width),
            Space::new().width(Length::Fill),
        ]
        .spacing(d.space.sm)
        .align_y(alignment::Vertical::Center)
        .padding([0.0, d.space.md]);

        let networks = adapter_rows(snapshot, self.alternate_adapters);
        let total = networks.len();
        let grouped = d.networks.group_by_kind;
        let capacity = adapter_capacity(size.height);
        let range = page_window(total, self.network_offset, capacity);
        let mut rows = column![].spacing(0.0);
        let mut previous_group = None;
        for network in &networks[range.clone()] {
            let alternate = is_alternate_adapter(network.interface);
            if grouped && previous_group != Some(alternate) {
                previous_group = Some(alternate);
                rows = rows.push(section_row(if alternate {
                    self.t("备选网卡", "Other adapters")
                } else {
                    self.t("常用网卡", "Primary adapters")
                }));
            }
            let name_width = if self.compact_dashboard() {
                size.width - 2. * d.card.pad - use_width - 24.
            } else {
                name_width
            };
            rows = rows.push(self.network_row(network, widths, name_width));
        }
        if networks.is_empty() {
            rows = rows.push(
                container(
                    text(self.t("没有可显示的网卡", "No adapters to show")).size(d.typography.body),
                )
                .padding(d.space.lg),
            );
        }

        let editable = self.snapshot_current && !self.busy;
        let mut content = column![].spacing(d.card.gap);
        if snapshot.settings.interface_id.is_some() {
            content = content.push(
                button(
                    text(self.t("恢复自动选择网卡", "Use automatic adapter selection"))
                        .size(d.typography.meta),
                )
                .on_press_maybe(editable.then_some(Message::InterfaceSelected(None)))
                .style(design::bare_button),
            );
        }
        if self.enabling_automatic {
            let ready = editable
                && selected_binding(snapshot).is_some()
                && snapshot.environment != Environment::NonCampus
                && !bitnet_runtime::engine::uses_system_authentication(snapshot);
            let toolbar = row![Space::new().width(Length::Fill)]
                .spacing(d.space.sm)
                .align_y(alignment::Vertical::Center)
                .push(
                    button(text(self.t("取消", "Cancel")).size(d.typography.meta))
                        .on_press(Message::NetworkBack)
                        .style(design::bare_button),
                )
                .push(
                    button(text(self.t("继续", "Continue")).size(d.typography.meta))
                        .on_press_maybe(ready.then_some(Message::BeginAutomatic)),
                );
            content = content.push(toolbar);
        }

        if self.compact_dashboard() {
            if let Some(toggle) = self.alternate_adapter_toggle(capacity) {
                content = content.push(toggle);
            }
        } else {
            content = content.push(header).push(Self::rule(false));
        }
        content = content.push(rows);
        if total > capacity {
            content =
                content.push(self.page_controls(total, range, capacity, Message::NetworkPage));
        }
        card(content).into()
    }

    fn network_row<'a>(
        &'a self,
        network: &AdapterRow<'_>,
        widths: (f32, f32, f32),
        name_width: f32,
    ) -> Element<'a, Message> {
        let d = design::get();
        let (use_width, type_width, state_width) = widths;
        let item = network.interface;
        let virtual_adapter = item.virtual_adapter;
        let initial_binding = item.binding();
        let pinned_adapter = self
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.settings.interface_id.is_some());
        let marked = network.pinned || (network.active && !pinned_adapter);
        let selectable = network.connected
            && initial_binding.is_some()
            && !network.pinned
            && self.snapshot_current
            && !self.busy;
        let label = match network.ssid {
            Some(ssid) => format!("{}({ssid})", item.name),
            None => item.name.clone(),
        };
        let dns = item.dns.first();
        let name = adapter_name(&label, name_width, design::family(), d.typography.body);
        let state = badge_cell(
            if network.connected {
                self.t("已连接", "Connected")
            } else {
                self.t("未连接", "Disconnected")
            },
            if network.connected {
                design::success
            } else {
                design::muted
            },
            state_width,
        );
        let trust = match network.permission {
            Some(true) => badge_cell(
                self.t("已信任", "Trusted"),
                design::success,
                self.trust_column_width(),
            ),
            Some(false) => badge_cell(
                self.t("已忽略", "Ignored"),
                design::muted,
                self.trust_column_width(),
            ),
            None => column_label("—", self.trust_column_width()),
        };
        let action_width = use_width;
        let chooser: Element<'_, Message> = if marked {
            container(
                text(if network.active {
                    self.t("当前", "Current")
                } else {
                    self.t("已选", "Selected")
                })
                .size(12.)
                .style(design::text_style(design::success)),
            )
            .width(Length::Fixed(action_width))
            .align_x(alignment::Horizontal::Center)
            .into()
        } else {
            let chooser =
                button(
                    container(
                        text(self.t("选择", "Select"))
                            .size(12.)
                            .style(design::text_style(design::text)),
                    )
                    .center_x(Length::Fill),
                )
                .on_press_maybe(selectable.then(|| {
                    Message::InterfaceSelected(Some((item.id.clone(), item.ssid.clone())))
                }))
                .padding([3.0, 0.0])
                .width(Length::Fixed(action_width))
                .style(design::bare_button);
            if selectable {
                chooser.into()
            } else {
                mouse_area(chooser)
                    .interaction(mouse::Interaction::NotAllowed)
                    .into()
            }
        };
        let kind = badge_cell(
            if virtual_adapter {
                self.t("虚拟", "Virtual")
            } else {
                self.t("物理", "Physical")
            },
            design::muted,
            type_width,
        );
        let cells: Element<'_, Message> = if self.compact_dashboard() {
            container(
                row![name, chooser]
                    .width(Length::Fill)
                    .align_y(alignment::Vertical::Center),
            )
            .width(Length::Fill)
            .padding(6)
            .into()
        } else {
            row![
                trust,
                kind,
                state,
                container(name)
                    .height(Length::Fixed(22.0))
                    .width(Length::Fixed(name_width))
                    .align_y(alignment::Vertical::Center)
                    .clip(true),
                container(ip_chip(
                    &dns.map_or_else(|| "—".to_owned(), ToString::to_string),
                    self.address_visible(),
                ))
                .width(Length::Fixed(d.networks.dns_width))
                .align_x(alignment::Horizontal::Center),
                chooser,
                Space::new().width(Length::Fill),
            ]
            .spacing(d.space.sm)
            .align_y(alignment::Vertical::Center)
            .padding([d.networks.row_pad_y, d.space.md])
            .into()
        };
        let highlight = if network.pinned {
            0.15
        } else if network.active {
            0.08
        } else {
            0.0
        };
        container(cells)
            .width(Length::Fill)
            .style(design::tint(design::accent, highlight))
            .into()
    }

    fn profile_page(&self, size: Size) -> Element<'_, Message> {
        let d = design::get();
        let Some(snapshot) = &self.snapshot else {
            return card(text(self.t("尚未连接后台", "Engine disconnected"))).into();
        };
        let profiles = &snapshot.settings.profiles;
        let capacity = page_capacity(size.height, 190.0, 66.0, 8);
        let range = page_window(profiles.len(), self.network_offset, capacity);
        let enabled = self.snapshot_current && !self.busy;
        let mut entries = column![].spacing(5);
        for profile in &profiles[range.clone()] {
            let active = snapshot.settings.active_profile.as_deref() == Some(profile.id.as_str());
            let adapter_name = profile
                .interface_id
                .as_ref()
                .and_then(|id| snapshot.interfaces.iter().find(|adapter| &adapter.id == id))
                .map(|adapter| adapter.name.as_str())
                .unwrap_or_else(|| {
                    if profile.interface_id.is_some() {
                        self.t("已保存网卡", "Saved adapter")
                    } else {
                        self.t("自动选择网卡", "Automatic adapter")
                    }
                });
            let summary = format!(
                "{}{}",
                if active {
                    self.t("当前环境 · ", "Active · ")
                } else {
                    ""
                },
                adapter_name,
            );
            entries = entries.push(
                container(
                    row![
                        column![
                            fitted_text(&profile.name, 16.0),
                            row![fitted_text(summary, 12.0),]
                                .spacing(d.space.sm)
                                .align_y(alignment::Vertical::Center),
                        ]
                        .spacing(3)
                        .width(Length::Fill),
                        button(self.t("选择", "Select"))
                            .on_press_maybe(
                                (enabled && !active)
                                    .then(|| Message::ProfileSelect(profile.id.clone()))
                            )
                            .style(action_style),
                        button(trash_icon(14.0))
                            .on_press_maybe(enabled.then(|| Message::Ask(
                                Confirmation::DeleteProfile(profile.id.clone())
                            )))
                            .width(Length::Fixed(28.0))
                            .padding([d.space.xs, 0.0])
                            .style(design::bare_button),
                    ]
                    .spacing(8)
                    .align_y(alignment::Vertical::Center),
                )
                .padding([6, 10])
                .width(Length::Fill)
                .style(design::panel),
            );
        }
        if profiles.is_empty() {
            entries = entries.push(text(self.t("还没有认证环境", "No authentication profiles")));
        }
        let fields = super::input(self.t("环境名称", "Profile name"), &self.profile_name)
            .on_input(Message::ProfileNameChanged);
        let replacing = profiles
            .iter()
            .any(|profile| profile.name.trim() == self.profile_name.trim());
        let note = if self.draft.dirty {
            self.t(
                "请先保存或放弃未保存的设置。",
                "Save or discard your pending settings first.",
            )
        } else if replacing {
            self.t(
                "保存将更新同名环境。",
                "Saving will update the profile with this name.",
            )
        } else {
            self.t(
                "将当前已应用的网关、网卡、账号和规则保存为环境。",
                "Capture the applied gateway, adapter, account, and rules.",
            )
        };
        column![
            entries,
            self.page_controls(profiles.len(), range, capacity, Message::NetworkPage),
            card(
                column![
                    text(note).size(12),
                    fields,
                    button(self.t("保存环境", "Save profile"))
                        .on_press_maybe(
                            (enabled && !self.profile_name.trim().is_empty())
                                .then_some(Message::ProfileSave)
                        )
                        .style(design::solid),
                ]
                .spacing(7)
            ),
        ]
        .spacing(9)
        .into()
    }

    fn ipv6_page(&self, size: Size) -> Element<'_, Message> {
        let d = design::get();
        let Some(snapshot) = &self.snapshot else {
            return card(text(self.t("尚未连接后台", "Engine disconnected"))).into();
        };
        let editable = ipv6_maintenance_available(snapshot);
        let mut body = column![].spacing(d.card.gap);
        let hint = if editable {
            self.t(
                "更改需要管理员确认，远程桌面可能会断开。",
                "Changes need administrator approval and may disconnect Remote Desktop.",
            )
        } else if preview_only()
            || snapshot
                .capabilities
                .iter()
                .any(|item| item == "simulation")
        {
            self.t(
                "模拟模式仅显示网卡状态。请在 Windows 实际会话中更改 IPv6 设置。",
                "Simulation shows adapter status only. Use a Windows session to change IPv6 settings.",
            )
        } else {
            self.t(
                "仅可在 Windows 正常运行时更改网卡的 IPv6 设置。",
                "Adapter IPv6 settings can only be changed in a regular Windows session.",
            )
        };
        body = body.push(
            text(hint)
                .size(d.typography.meta)
                .style(design::text_style(design::muted)),
        );
        let mut interfaces: Vec<_> = snapshot
            .interfaces
            .iter()
            .filter(|adapter| adapter.ipv6_operable() || !is_loopback(adapter))
            .collect();
        let active = ipv6_adapter(snapshot);
        let is_active = |adapter: &NetworkInterface| {
            active.is_some_and(|item| item.id == adapter.id && item.index == adapter.index)
        };
        interfaces.sort_by_key(|adapter| {
            (
                !is_active(adapter),
                !adapter.ipv6_operable(),
                !adapter.up,
                adapter.index,
            )
        });
        if interfaces.is_empty() {
            return card(body.push(text(self.t("没有可管理的网卡", "No manageable adapters"))))
                .into();
        }
        let row_height = match (editable, size.width < 480.0) {
            (true, true) => 144.0,
            (true, false) => 104.0,
            (false, _) => 54.0,
        };
        let capacity = page_capacity(size.height, 200.0, row_height, 8);
        let range = page_window(interfaces.len(), self.network_offset, capacity);
        for adapter in &interfaces[range.clone()] {
            let mut heading = row![fitted_text(&adapter.name, d.typography.body)]
                .spacing(d.space.sm)
                .align_y(alignment::Vertical::Center);
            if is_active(adapter) {
                heading =
                    heading.push(badge(self.t("当前网卡", "Active adapter"), design::success));
            }
            let (caption, operable) = self.ipv6_maintenance_caption(adapter, editable);
            let mut entry = column![
                heading,
                text(caption)
                    .size(d.typography.meta)
                    .style(design::text_style(design::muted))
            ]
            .spacing(d.space.xs);
            if operable {
                entry = entry.push(self.ipv6_actions(adapter));
            }
            body = body.push(entry);
        }
        if interfaces.len() > capacity {
            body = body.push(self.page_controls(
                interfaces.len(),
                range,
                capacity,
                Message::NetworkPage,
            ));
        }
        card(body).into()
    }

    pub(super) fn ipv6_maintenance_caption(
        &self,
        adapter: &NetworkInterface,
        editable: bool,
    ) -> (String, bool) {
        use bitnet_core::Ipv6MaintenanceRole::*;
        let mut caption = self.ipv6_address_summary(adapter);
        if !adapter.ipv6_config.trusted {
            caption.push_str(self.t(" · 策略待刷新", " · Policy pending refresh"));
        }
        let reason = if !adapter.up || adapter.ipv6_maintenance == Disconnected {
            self.t("未连接", "Disconnected")
        } else if !adapter.ipv6_config.trusted {
            return (caption, false);
        } else if !editable {
            self.t("只读", "Read only")
        } else if ipv6_maintenance_target(adapter).is_some() {
            return (caption, true);
        } else {
            match adapter.ipv6_maintenance {
                NoHost => self.t("无有效主机配置", "No usable host configuration"),
                HostOnly => self.t("仅限主机内部网络", "Host-only network"),
                Unsupported => self.t("接口类型仅供查看", "Read-only interface type"),
                _ => self.t(
                    "网卡状态未确认，仅供查看",
                    "Adapter unconfirmed · Read only",
                ),
            }
        };
        caption.push_str(" · ");
        caption.push_str(reason);
        (caption, false)
    }

    pub(super) fn ipv6_address_summary(&self, adapter: &NetworkInterface) -> String {
        use bitnet_core::{Ipv6AddressState, Ipv6Lifetime, Ipv6Origin};
        let binding = match adapter.ipv6_enabled {
            Some(false) => return self.t("IPv6 已禁用", "IPv6 disabled").into(),
            Some(true) => self.t("IPv6 已启用", "IPv6 enabled"),
            None => self.t("IPv6 绑定未知", "IPv6 binding unknown"),
        };
        let mut parts = vec![binding.to_owned()];
        // Source labels describe actual addresses; policy values come from the
        // fresh Get-NetIPInterface snapshot.
        let global = adapter.ipv6_details.iter().filter(|a| a.is_global());
        if global.clone().next().is_none() {
            if adapter
                .ipv6
                .iter()
                .copied()
                .any(bitnet_core::is_public_ipv6)
            {
                parts.push(self.t("来源未知", "Unknown source").into());
            } else if adapter.ipv6_enabled == Some(true) {
                parts.push(self.t("无全局地址", "No global address").into());
            }
            return parts.join(" · ");
        }
        let mut source = |name: &str, matches: fn(&Ipv6AddressInfo) -> bool| {
            let mut addresses = global.clone().filter(|a| matches(a));
            if addresses.clone().next().is_none() {
                return;
            }
            if addresses.all(|a| {
                a.valid_lifetime != Ipv6Lifetime::Seconds(0)
                    && (a.state == Ipv6AddressState::Deprecated
                        || a.preferred_lifetime == Ipv6Lifetime::Seconds(0))
            }) {
                parts.push(format!("{name} {}", self.t("已弃用", "deprecated")));
            } else {
                parts.push(name.to_owned());
            }
        };
        source("DHCPv6", Ipv6AddressInfo::is_dhcp);
        source("SLAAC", Ipv6AddressInfo::is_slaac);
        source(self.t("静态配置", "Static"), |a| {
            a.prefix_origin == Ipv6Origin::Manual && !a.is_dhcp()
        });
        if parts.len() == 1 {
            parts.push(self.t("来源未知", "Unknown source").into());
        }
        if global
            .clone()
            .all(|a| a.state != Ipv6AddressState::Unknown && !a.is_preferred())
        {
            parts.push(self.t("无首选地址", "No preferred address").into());
        }
        parts.join(" · ")
    }

    pub(super) fn ipv6_actions(&self, adapter: &NetworkInterface) -> Element<'_, Message> {
        let Some(interface) = ipv6_maintenance_target(adapter) else {
            return Space::new().into();
        };
        if !adapter.ipv6_config.trusted {
            return Space::new().into();
        }
        let editable =
            !self.busy && !self.connecting && self.ipv6_maintenance_adapter(&interface).is_some();
        let d = design::get();
        let update = adapter.ipv6_update();
        let mut entries: Vec<(MaintenanceAction, &'static str, bool)> = Vec::new();
        if update.dhcp {
            entries.push((
                MaintenanceAction::RenewDhcpv6 {
                    interface: interface.clone(),
                },
                self.ipv6_renew_action_label(update.dhcp_recommended),
                update.dhcp_recommended,
            ));
        }
        if update.slaac {
            entries.push((
                MaintenanceAction::RefreshSlaac {
                    interface: interface.clone(),
                },
                self.ipv6_slaac_action_label(update.slaac_recommended),
                update.slaac_recommended,
            ));
        }
        if adapter.ipv6_enabled == Some(true) {
            if !update.slaac {
                let reset = MaintenanceAction::ResetIpv6 {
                    interface: interface.clone(),
                };
                let label = self.ipv6_repair_label(&reset);
                entries.push((reset, label, false));
            }
            let disable = MaintenanceAction::DisableIpv6 {
                interface: interface.clone(),
            };
            let label = self.ipv6_repair_label(&disable);
            entries.push((disable, label, false));
        } else {
            let enable = MaintenanceAction::EnableIpv6 { interface };
            let label = self.ipv6_repair_label(&enable);
            entries.push((enable, label, true));
        }
        let mut actions = row![].spacing(d.space.sm);
        for (action, label, primary) in entries {
            if !ipv6_action_available(adapter, &action) {
                continue;
            }
            let control =
                button(text(label).size(d.typography.body)).padding([d.space.xs + 2.0, d.space.sm]);
            let control = if primary {
                control.style(design::solid)
            } else {
                control.style(design::bare_button)
            };
            actions = actions.push(control.on_press_maybe(
                editable.then_some(Message::Ask(Confirmation::Maintenance(action))),
            ));
        }
        if let Some(hint) = self.ipv6_recommendation_hint(update) {
            actions = actions.push(
                text(hint)
                    .size(d.typography.meta)
                    .style(design::text_style(design::success)),
            );
        }
        actions.wrap().into()
    }

    fn rule_page(&self, size: Size) -> Element<'_, Message> {
        let rules = &self.draft.settings.rules;
        let capacity = page_capacity(size.height, 153.0, 62.0, 10);
        let range = page_window(rules.len(), self.network_offset, capacity);
        let enabled = self.snapshot_current && !self.busy;
        let mut entries = column![].spacing(5);
        for i in range.clone() {
            entries = entries.push(self.rule_entry(&rules[i], i, enabled));
        }
        if rules.is_empty() {
            entries = entries.push(text(self.t("还没有网络规则", "No network rules")));
        }
        column![
            entries,
            row![
                button(self.t("添加规则", "Add rule"))
                    .on_press_maybe(enabled.then_some(Message::BeginRule)),
                text(self.t(
                    "优先级高的规则先匹配。",
                    "Higher-priority rules match first."
                ))
                .size(12),
            ]
            .spacing(9)
            .align_y(alignment::Vertical::Center),
            self.page_controls(rules.len(), range, capacity, Message::NetworkPage),
        ]
        .spacing(9)
        .into()
    }

    fn rule_entry<'a>(
        &'a self,
        item: &'a NetworkRule,
        index: usize,
        enabled: bool,
    ) -> Element<'a, Message> {
        let d = design::get();
        let action = if item.ignore {
            self.t("忽略", "Ignore")
        } else {
            self.t("认证", "Authenticate")
        };
        let detail = format!(
            "{} · SSID {} · {} {}",
            item.priority,
            item.ssid.as_deref().unwrap_or("*"),
            self.t("账号", "Account"),
            item.account_id
                .as_deref()
                .unwrap_or_else(|| self.t("当前", "Selected")),
        );
        container(
            row![
                column![
                    fitted_text(format!("{} · {action}", item.name), 16.0),
                    row![
                        fitted_text(detail, 12.0),
                        text(self.t("网关", "Gateway"))
                            .size(d.typography.meta)
                            .style(design::text_style(design::muted)),
                        ip_chip(
                            &item.gateway.map_or_else(|| "—".into(), |ip| ip.to_string()),
                            self.address_visible(),
                        ),
                    ]
                    .spacing(d.space.sm)
                    .align_y(alignment::Vertical::Center),
                ]
                .spacing(3)
                .width(Length::Fill),
                button(self.t("编辑", "Edit"))
                    .on_press_maybe(enabled.then_some(Message::RuleEdit(index)))
                    .style(action_style),
                button(trash_icon(14.0))
                    .on_press_maybe(
                        enabled.then(|| Message::Ask(Confirmation::DeleteRule(item.id.clone())))
                    )
                    .width(Length::Fixed(28.0))
                    .padding([d.space.xs, 0.0])
                    .style(design::bare_button),
            ]
            .align_y(alignment::Vertical::Center)
            .spacing(8),
        )
        .padding([6, 10])
        .width(Length::Fill)
        .style(design::panel)
        .into()
    }

    fn rule_editor(&self, width: f32) -> Element<'_, Message> {
        let enabled = self.snapshot_current && !self.busy;
        let account_options: Vec<String> =
            self.snapshot.as_ref().map_or_else(Vec::new, |snapshot| {
                snapshot
                    .accounts
                    .iter()
                    .map(|account| account.id.clone())
                    .collect()
            });
        let account_label = |id: &String| {
            self.snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.accounts.iter().find(|account| &account.id == id))
                .map_or_else(|| id.clone(), super::account_label)
        };
        let ignore = checkbox(self.rule.ignore)
            .label(self.t("忽略此网络", "Ignore this network"))
            .text_size(12)
            .on_toggle(Message::RuleIgnoreChanged);
        let accounts = pick_list(
            account_options
                .iter()
                .find(|id| *id == &self.rule.account_id)
                .cloned(),
            account_options,
            account_label,
        )
        .placeholder(self.t("选择已保存账号", "Choose saved account"))
        .text_size(12)
        .width(158)
        .on_select(Message::RuleAccountChanged)
        .style(design::picker);
        let buttons = row![
            button(self.t("取消", "Cancel"))
                .on_press(Message::RuleCancel)
                .style(action_style),
            button(self.t("保存规则", "Save rule"))
                .on_press_maybe(enabled.then_some(Message::RuleSave)),
        ]
        .spacing(8);
        let controls: Element<'_, Message> = if width < 490. {
            column![
                ignore,
                accounts,
                container(buttons).align_right(Length::Fill)
            ]
            .spacing(6)
            .into()
        } else {
            row![ignore, accounts, Space::new().width(Length::Fill), buttons]
                .spacing(8)
                .align_y(alignment::Vertical::Center)
                .into()
        };
        column![
            row![
                super::input(self.t("规则名称", "Rule name"), &self.rule.name)
                    .on_input(Message::RuleNameChanged),
                super::input(self.t("优先级", "Priority"), &self.rule.priority)
                    .on_input(Message::RulePriorityChanged)
                    .width(125),
            ]
            .spacing(8),
            row![
                super::input(
                    self.t("网卡 ID（可空）", "Adapter ID (optional)"),
                    &self.rule.interface_id
                )
                .on_input(Message::RuleInterfaceChanged),
                super::input("SSID", &self.rule.ssid).on_input(Message::RuleSsidChanged),
            ]
            .spacing(8),
            row![
                super::input(
                    self.t("网关 IPv4（可空）", "Gateway IPv4 (optional)"),
                    &self.rule.gateway
                )
                .on_input(Message::RuleGatewayChanged),
                super::input(
                    self.t("账号 ID（可空）", "Account ID (optional)"),
                    &self.rule.account_id
                )
                .on_input(Message::RuleAccountChanged),
            ]
            .spacing(8),
            controls,
        ]
        .spacing(7)
        .into()
    }
}

pub(super) fn optional_adapter(snapshot: &Snapshot, adapter: &NetworkInterface) -> bool {
    is_alternate_adapter(adapter)
        && snapshot.settings.interface_id.as_ref() != Some(&adapter.id)
        && snapshot
            .active_binding
            .as_ref()
            .is_none_or(|binding| binding.interface_id != adapter.id)
}

pub(super) fn alternate_count(snapshot: &Snapshot) -> usize {
    snapshot
        .interfaces
        .iter()
        .filter(|i| optional_adapter(snapshot, i))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitnet_core::{NetworkPermission, Scope};

    #[test]
    fn showing_other_adapters_reveals_a_new_row_and_hiding_restores_the_primary_page() {
        let mut app = crate::tests::login_fixture();
        app.page = Page::Networks;
        let snapshot = app.snapshot.as_mut().unwrap();
        // Both active and pinned virtual adapters are already visible before expansion.
        snapshot.interfaces[0].alternate_adapter = true;
        for (index, id, alternate) in [(6, "other", true), (7, "wired", false), (8, "pin", true)] {
            let mut adapter = snapshot.interfaces[0].clone();
            adapter.index = index;
            adapter.id = id.into();
            adapter.alternate_adapter = alternate;
            snapshot.interfaces.push(adapter);
        }
        snapshot.settings.interface_id = Some("pin".into());
        app.draft.settings.interface_id = Some("pin".into());
        let ids = |show| {
            adapter_rows(snapshot, show)
                .into_iter()
                .map(|row| row.interface.id.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(false), ["pin", "ethernet", "wired"]);
        assert_eq!(ids(true), ["pin", "ethernet", "wired", "other"]);

        let capacity = adapter_capacity(262.);
        assert_eq!(capacity, 1);
        let _ = app.update(Message::NetworkPage(1));
        let _ = app.update(Message::ToggleAlternateAdapters(capacity));
        assert!(app.alternate_adapters);
        assert_eq!(app.network_offset, 3);
        let _ = app.update(Message::NetworkPage(0));
        let _ = app.update(Message::ToggleAlternateAdapters(capacity));
        assert!(!app.alternate_adapters);
        assert_eq!(app.network_offset, 1);

        // Page two already contains the new row when it can fit two entries.
        let _ = app.update(Message::NetworkPage(2));
        let _ = app.update(Message::ToggleAlternateAdapters(2));
        assert_eq!(app.network_offset, 2);
        assert_eq!(app.draft.settings.interface_id.as_deref(), Some("pin"));
        assert!(!app.draft.dirty);
    }

    #[test]
    fn remembered_ssid_keeps_its_pin_and_permission_without_trusting_the_live_network() {
        let mut snapshot = Snapshot::new(Scope::User);
        let wlan: NetworkInterface = serde_json::from_value(serde_json::json!({
            "id": "wifi",
            "name": "WLAN",
            "index": 15,
            "ipv4": ["10.1.3.4"],
            "gateway": "10.1.3.1",
            "up": true,
            "wireless": true,
            "ssid": "Current",
            "virtual_adapter": false
        }))
        .unwrap();
        let mut remembered = wlan.clone();
        remembered.ssid = Some("Remembered".into());
        let fingerprint = fingerprint_for(
            &snapshot.settings.gateway,
            &remembered,
            &remembered.binding().unwrap(),
        )
        .unwrap();
        snapshot.settings.interface_id = Some(wlan.id.clone());
        snapshot.settings.interface_ssid = remembered.ssid.clone();
        snapshot
            .settings
            .network_permissions
            .push(NetworkPermission {
                fingerprint,
                interface_id: remembered.id,
                adapter_name: remembered.name,
                ssid: remembered.ssid,
                allowed: true,
            });
        snapshot.interfaces.push(wlan);
        let rows = adapter_rows(&snapshot, false);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].ssid, Some("Remembered"));
        assert_eq!(rows[0].permission, Some(true));
        assert!(rows[0].pinned);
        assert!(!rows[0].connected);
        assert_eq!(rows[1].ssid, Some("Current"));
        assert_eq!(rows[1].permission, None);
        assert!(!rows[1].pinned);
        assert!(rows[1].connected);
    }
}
