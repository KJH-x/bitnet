//! Windows host-side IPv6 maintenance facts, independent of authentication
//! adapter preference and the user-editable interface alias.
use super::*;
use bitnet_core::{Ipv6Config, Ipv6MaintenanceRole};
use std::collections::HashMap;

/// The interface LUID is shared across IPv4 and IPv6. Keep the family so
/// a stale route for a protocol no longer bound cannot qualify an adapter.
pub(super) struct DefaultRoutes(HashMap<u64, u32>);

impl DefaultRoutes {
    pub(super) fn read() -> Option<Self> {
        let mut table = ptr::null_mut();
        // SAFETY: IP Helper allocates NumEntries consecutive rows following
        // the header (including alignment padding). Copy only scalar values
        // and release the table before the adapter snapshot is published.
        unsafe {
            if GetIpForwardTable2(AF_UNSPEC, &mut table) != 0 || table.is_null() {
                return None;
            }
            let rows = std::slice::from_raw_parts(
                ptr::addr_of!((*table).Table).cast::<MIB_IPFORWARD_ROW2>(),
                (*table).NumEntries as usize,
            );
            let routes = Self::from_rows(rows);
            FreeMibTable(table.cast());
            Some(routes)
        }
    }

    fn from_rows(rows: &[MIB_IPFORWARD_ROW2]) -> Self {
        let mut routes = HashMap::new();
        for route in rows {
            if route.DestinationPrefix.PrefixLength != 0
                || route.Loopback
                || (!route.Immortal && route.ValidLifetime == 0)
            {
                continue;
            }
            // SAFETY: family is the common leading field of SOCKADDR_INET;
            // Value is the complete 64-bit NET_LUID representation.
            let family = unsafe { route.DestinationPrefix.Prefix.si_family };
            let flag = match family {
                AF_INET => IP_ADAPTER_IPV4_ENABLED,
                AF_INET6 => IP_ADAPTER_IPV6_ENABLED,
                _ => continue,
            };
            let luid = unsafe { route.InterfaceLuid.Value };
            *routes.entry(luid).or_insert(0) |= flag;
        }
        Self(routes)
    }

    pub(super) fn contains(&self, luid: u64, flags: u32) -> bool {
        self.0
            .get(&luid)
            .is_some_and(|families| flags & families != 0)
    }
}

pub(super) fn host_address(ip: IpAddr, state: NL_DAD_STATE, lifetime: u32, flags: u32) -> bool {
    if lifetime == 0 || !(state == IpDadStatePreferred || state == IpDadStateDeprecated) {
        return false;
    }
    match ip {
        IpAddr::V4(ip) => {
            flags & IP_ADAPTER_IPV4_ENABLED != 0
                && !ip.is_unspecified()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_multicast()
                && !ip.is_broadcast()
        }
        IpAddr::V6(ip) => {
            flags & IP_ADAPTER_IPV6_ENABLED != 0
                && matches!(
                    Ipv6Scope::of(ip),
                    Ipv6Scope::Global | Ipv6Scope::UniqueLocal
                )
        }
    }
}

pub(super) fn maintenance_role(
    adapter: &IP_ADAPTER_ADDRESSES_LH,
    row: Option<&MIB_IF_ROW2>,
    description: &str,
    flags: u32,
    host_address: bool,
    default_route: Option<bool>,
) -> Ipv6MaintenanceRole {
    use Ipv6MaintenanceRole::*;
    if !matches!(adapter.IfType, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211) {
        return Unsupported;
    }
    let Some(row) = row else {
        return Unknown;
    };
    let interface_flags = row.InterfaceAndOperStatusFlags._bitfield;
    let physical = interface_flags & HARDWARE_INTERFACE != 0;
    if row.TunnelType != TUNNEL_TYPE_NONE
        || interface_flags & FILTER_INTERFACE != 0
        || (!physical && !hyper_v_miniport(adapter.IfType, description))
    {
        return Unsupported;
    }
    // Includes a Hyper-V physical uplink with both host protocols unbound.
    if flags & (IP_ADAPTER_IPV4_ENABLED | IP_ADAPTER_IPV6_ENABLED) == 0 {
        return NoHost;
    }
    if adapter.OperStatus != IfOperStatusUp
        || row.OperStatus != IfOperStatusUp
        || row.MediaConnectState == MediaConnectStateDisconnected
    {
        return Disconnected;
    }
    if row.MediaConnectState != MediaConnectStateConnected {
        return Unknown;
    }
    // A private IPv4 address alone also occurs on host-only virtual switches.
    if (physical && host_address) || default_route == Some(true) {
        Connected
    } else if default_route.is_none() {
        Unknown
    } else if physical {
        NoHost
    } else {
        HostOnly
    }
}

pub(super) fn configuration(
    luid: &NET_LUID_LH,
    flags: u32,
    dhcp_server: Option<IpAddr>,
) -> Ipv6Config {
    if flags & IP_ADAPTER_IPV6_ENABLED == 0 {
        return Ipv6Config::default();
    }
    let mut row = MIB_IPINTERFACE_ROW {
        Family: AF_INET6,
        InterfaceLuid: *luid,
        ..Default::default()
    };
    // SAFETY: the per-family row is owned by this call and identified by LUID.
    let found = unsafe { GetIpInterfaceEntry(&mut row) == 0 };
    configuration_facts(found.then_some(&row), flags, dhcp_server)
}

#[allow(non_upper_case_globals)]
fn configuration_facts(
    row: Option<&MIB_IPINTERFACE_ROW>,
    flags: u32,
    dhcp_server: Option<IpAddr>,
) -> Ipv6Config {
    // IP_ADAPTER_DHCP_ENABLED is IPv4. Neither the RA managed bit nor an
    // absent DHCPv6 server proves the state of the DHCPv6 client.
    let dhcp = match dhcp_server {
        Some(IpAddr::V6(ip)) if !ip.is_unspecified() && !ip.is_multicast() && !ip.is_loopback() => {
            Some(true)
        }
        _ => None,
    };
    let managed = row.map_or(flags & IP_ADAPTER_IPV6_MANAGE_ADDRESS_CONFIG != 0, |row| {
        row.ManagedAddressConfigurationSupported
    });
    let router_discovery = match row.map(|row| row.RouterDiscoveryBehavior) {
        Some(RouterDiscoveryEnabled) => Some(true),
        Some(RouterDiscoveryDisabled) => Some(false),
        _ => None,
    };
    Ipv6Config {
        dhcp,
        managed: Some(managed),
        router_discovery,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Ipv6MaintenanceRole::*;

    const V4: u32 = IP_ADAPTER_IPV4_ENABLED;
    const V6: u32 = IP_ADAPTER_IPV6_ENABLED;

    #[test]
    #[ignore = "manual read-only comparison against the host's adapter inventory"]
    fn inspect_windows_ipv6_maintenance() {
        let adapters = interfaces().expect("read Windows adapter inventory");
        assert!(!adapters.is_empty());
        for adapter in adapters {
            let update = adapter.ipv6_update();
            println!(
                "index={} role={:?} update={update:?} config={:?}",
                adapter.index, adapter.ipv6_maintenance, adapter.ipv6_config,
            );
            if adapter.ipv6_maintenance != Connected || adapter.ipv6_enabled != Some(true) {
                assert_eq!(update, bitnet_core::Ipv6Update::default());
            }
        }
    }

    fn link(hardware: bool) -> (IP_ADAPTER_ADDRESSES_LH, MIB_IF_ROW2) {
        let adapter = IP_ADAPTER_ADDRESSES_LH {
            IfType: IF_TYPE_ETHERNET_CSMACD,
            OperStatus: IfOperStatusUp,
            ..Default::default()
        };
        let row = MIB_IF_ROW2 {
            InterfaceAndOperStatusFlags: MIB_IF_ROW2_0 {
                _bitfield: if hardware { HARDWARE_INTERFACE } else { 0 },
            },
            OperStatus: IfOperStatusUp,
            MediaConnectState: MediaConnectStateConnected,
            ..Default::default()
        };
        (adapter, row)
    }

    #[test]
    fn hyper_v_host_requires_active_default_route_on_bound_stack() {
        let (adapter, row) = link(false);
        let role = |flags, address, route| {
            maintenance_role(
                &adapter,
                Some(&row),
                "hyper-v virtual ethernet adapter #3",
                flags,
                address,
                route,
            )
        };
        assert_eq!(role(V4 | V6, true, Some(true)), Connected);
        assert_eq!(role(V4, true, Some(true)), Connected);
        assert_eq!(role(V6, true, Some(true)), Connected);
        assert_eq!(role(V4 | V6, true, Some(false)), HostOnly);
        assert_eq!(role(V6, false, Some(false)), HostOnly);
        assert_eq!(role(V6, true, None), Unknown);
        assert_eq!(role(0, false, Some(true)), NoHost);
        let (_, uplink) = link(true);
        assert_eq!(
            maintenance_role(&adapter, Some(&uplink), "ethernet", 0, false, Some(false)),
            NoHost
        );
    }

    #[test]
    fn hardware_needs_media_host_binding_and_layer_three() {
        let (mut adapter, mut row) = link(true);
        let role = |adapter: &_, row: &_, host, default| {
            maintenance_role(adapter, Some(row), "physical", V4, host, Some(default))
        };
        assert_eq!(role(&adapter, &row, false, false), NoHost);
        assert_eq!(role(&adapter, &row, false, true), Connected);
        assert_eq!(role(&adapter, &row, true, false), Connected);
        adapter.IfType = IF_TYPE_IEEE80211;
        assert_eq!(role(&adapter, &row, true, false), Connected);
        row.MediaConnectState = MediaConnectStateUnknown;
        assert_eq!(role(&adapter, &row, true, true), Unknown);
        row.MediaConnectState = MediaConnectStateDisconnected;
        assert_eq!(role(&adapter, &row, true, true), Disconnected);
        row.MediaConnectState = MediaConnectStateConnected;
        adapter.OperStatus = IfOperStatusDown;
        assert_eq!(role(&adapter, &row, true, true), Disconnected);
        adapter.OperStatus = IfOperStatusUp;
        row.OperStatus = IfOperStatusDown;
        assert_eq!(role(&adapter, &row, true, true), Disconnected);
        assert_eq!(
            maintenance_role(&adapter, None, "", V6, true, Some(true)),
            Unknown
        );
    }

    #[test]
    fn virtual_ethernet_tunnels_and_filters_cannot_borrow_host_routes() {
        let (mut adapter, mut row) = link(false);
        let role = |adapter: &_, row: &_| {
            maintenance_role(adapter, Some(row), "virtual", V4, true, Some(true))
        };
        assert_eq!(role(&adapter, &row), Unsupported);
        row.InterfaceAndOperStatusFlags._bitfield = HARDWARE_INTERFACE | FILTER_INTERFACE;
        assert_eq!(role(&adapter, &row), Unsupported);
        row.InterfaceAndOperStatusFlags._bitfield = HARDWARE_INTERFACE;
        adapter.IfType = IF_TYPE_TUNNEL;
        assert_eq!(role(&adapter, &row), Unsupported);
        adapter.IfType = IF_TYPE_ETHERNET_CSMACD;
        row.TunnelType = TUNNEL_TYPE_OTHER;
        assert_eq!(role(&adapter, &row), Unsupported);
    }

    #[test]
    fn valid_deprecated_addresses_count_but_apipa_and_failed_dad_do_not() {
        let address = |ip: &str, state, seconds, flags| {
            host_address(ip.parse().unwrap(), state, seconds, flags)
        };
        for ip in ["192.168.10.4", "2001:da8::1", "fd00::1"] {
            assert!(address(ip, IpDadStatePreferred, u32::MAX, V4 | V6));
            assert!(address(ip, IpDadStateDeprecated, 1, V4 | V6));
            assert!(!address(ip, IpDadStateDeprecated, 0, V4 | V6));
            for state in [IpDadStateTentative, IpDadStateInvalid, IpDadStateDuplicate] {
                assert!(!address(ip, state, 99, V4 | V6));
            }
        }
        for ip in [
            "0.0.0.0",
            "127.0.0.1",
            "169.254.1.2",
            "fe80::1",
            "::1",
            "::",
        ] {
            assert!(!address(ip, IpDadStatePreferred, 900, V4 | V6));
        }
        assert!(!address("192.168.10.4", IpDadStatePreferred, 900, V6));
        assert!(!address("2001:da8::1", IpDadStatePreferred, 900, V4));
    }

    #[test]
    fn active_default_routes_are_keyed_by_luid_and_family() {
        let route = |luid, family, length, lifetime, loopback| MIB_IPFORWARD_ROW2 {
            InterfaceLuid: NET_LUID_LH { Value: luid },
            DestinationPrefix: IP_ADDRESS_PREFIX {
                Prefix: SOCKADDR_INET { si_family: family },
                PrefixLength: length,
            },
            ValidLifetime: lifetime,
            Loopback: loopback,
            ..Default::default()
        };
        let routes = DefaultRoutes::from_rows(&[
            route(1, AF_INET, 0, 40, false),
            route(1, AF_INET6, 0, 50, false),
            route(2, AF_INET6, 0, 1, false),
            route(3, AF_INET6, 64, 50, false),
            route(4, AF_INET, 0, 0, false),
            route(5, AF_INET6, 0, 50, true),
        ]);
        assert!(routes.contains(1, V4));
        assert!(routes.contains(1, V6));
        assert!(routes.contains(2, V6));
        assert!(!routes.contains(2, V4));
        for luid in 3..=6 {
            assert!(!routes.contains(luid, V4 | V6));
        }
    }

    #[test]
    fn dhcpv6_evidence_is_distinct_from_ipv4_dhcp_and_ra_flags() {
        let mut row = MIB_IPINTERFACE_ROW {
            ManagedAddressConfigurationSupported: true,
            RouterDiscoveryBehavior: RouterDiscoveryEnabled,
            ..Default::default()
        };
        let facts = configuration_facts(Some(&row), V6 | IP_ADAPTER_DHCP_ENABLED, None);
        assert_eq!(facts.dhcp, None);
        assert_eq!(facts.managed, Some(true));
        assert_eq!(facts.router_discovery, Some(true));
        row.ManagedAddressConfigurationSupported = false;
        row.RouterDiscoveryBehavior = RouterDiscoveryDisabled;
        let server = "fe80::1".parse().unwrap();
        let facts = configuration_facts(Some(&row), V6, Some(server));
        assert_eq!(facts.dhcp, Some(true));
        assert_eq!(facts.managed, Some(false));
        assert_eq!(facts.router_discovery, Some(false));
        row.RouterDiscoveryBehavior = RouterDiscoveryDhcp;
        assert_eq!(
            configuration_facts(Some(&row), V6, None).router_discovery,
            None
        );
        let facts = configuration_facts(None, V6 | IP_ADAPTER_IPV6_MANAGE_ADDRESS_CONFIG, None);
        assert_eq!(facts.router_discovery, None);
        assert_eq!(facts.managed, Some(true));
        assert_eq!(facts.dhcp, None);
    }
}
