use super::*;
pub(super) fn polling_only(_: &ChangeGuard) -> bool {
    false
}
use crate::{error, windows::wide_string};
use bitnet_core::{
    DnsConfiguration, DnsMode, ErrorCode, Ipv4Assignment, Ipv6AddressInfo, Ipv6AddressState,
    Ipv6Lifetime, Ipv6Origin, Ipv6Scope,
};
use std::{
    ffi::{c_void, CStr},
    mem::size_of,
    net::{IpAddr, Ipv6Addr},
    ptr,
};
use windows_sys::Win32::{
    Foundation::HANDLE,
    NetworkManagement::{IpHelper::*, Ndis::*},
    Networking::WinSock::*,
};

#[path = "network_windows/ipv6.rs"]
mod ipv6;

unsafe fn ipv4(address: *const SOCKADDR) -> Option<Ipv4Addr> {
    if address.is_null() || (*address).sa_family != AF_INET {
        return None;
    }
    Some(Ipv4Addr::from(
        (*address.cast::<SOCKADDR_IN>())
            .sin_addr
            .S_un
            .S_addr
            .to_ne_bytes(),
    ))
}

unsafe fn socket_ip(address: SOCKET_ADDRESS) -> Option<IpAddr> {
    let ptr = address.lpSockaddr;
    let len = usize::try_from(address.iSockaddrLength).ok()?;
    if ptr.is_null() || len < size_of::<ADDRESS_FAMILY>() {
        return None;
    }
    match (*ptr).sa_family {
        AF_INET if len >= size_of::<SOCKADDR_IN>() => ipv4(ptr).map(IpAddr::V4),
        AF_INET6 if len >= size_of::<SOCKADDR_IN6>() => {
            let raw = (*ptr.cast::<SOCKADDR_IN6>()).sin6_addr.u.Byte;
            Some(IpAddr::V6(Ipv6Addr::from(raw)))
        }
        _ => None,
    }
}

fn dns_mode(id: &str, ipv6: bool) -> Option<DnsMode> {
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{
            RegCloseKey, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE,
            RRF_RT_REG_SZ,
        },
    };
    if id.len() != 38 || !id.starts_with('{') || !id.ends_with('}') {
        return None;
    }
    let service = if ipv6 { "Tcpip6" } else { "Tcpip" };
    let path = crate::windows::wide(&format!(
        r"SYSTEM\CurrentControlSet\Services\{service}\Parameters\Interfaces\{id}"
    ));
    let mut key: HKEY = ptr::null_mut();
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            path.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut key,
        )
    };
    if opened != ERROR_SUCCESS {
        return None;
    }
    let name = crate::windows::wide("NameServer");
    let mut value = [0_u16; 1024];
    let mut bytes = size_of::<[u16; 1024]>() as u32;
    let result = unsafe {
        let result = RegGetValueW(
            key,
            ptr::null(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        );
        RegCloseKey(key);
        result
    };
    match result {
        ERROR_FILE_NOT_FOUND => Some(DnsMode::Automatic),
        ERROR_SUCCESS => {
            let value = String::from_utf16_lossy(&value[..(bytes as usize / 2).min(value.len())]);
            static_dns_mode(value.trim_matches(char::from(0)).trim(), ipv6)
        }
        _ => None,
    }
}

fn static_dns_mode(value: &str, ipv6: bool) -> Option<DnsMode> {
    if value.is_empty() {
        return Some(DnsMode::Automatic);
    }
    let mut servers = value
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .peekable();
    (servers.peek().is_some()
        && servers.all(|part| {
            part.split('%')
                .next()
                .and_then(|ip| ip.parse::<IpAddr>().ok())
                .is_some_and(|address| address.is_ipv6() == ipv6)
        }))
    .then_some(DnsMode::Manual)
}

#[cfg(test)]
#[test]
fn dns_mode_distinguishes_configured_families_without_guessing() {
    assert_eq!(static_dns_mode("", false), Some(DnsMode::Automatic));
    assert_eq!(
        static_dns_mode("1.1.1.1, 8.8.4.4", false),
        Some(DnsMode::Manual)
    );
    assert_eq!(
        static_dns_mode("2001:4860:4860::8888 fe80::2%4", true),
        Some(DnsMode::Manual)
    );
    assert_eq!(static_dns_mode("2001:4860:4860::8888", false), None);
    assert_eq!(static_dns_mode("unknown", true), None);
    assert_eq!(static_dns_mode(", ", false), None);
}

const HARDWARE_INTERFACE: u8 = 1;
const FILTER_INTERFACE: u8 = 2;

// Without a bound IP protocol, INCLUDE_ALL_INTERFACES also returns NDIS filter drivers.
// Keep the physical uplink of an external switch, but omit those driver layers.
fn inventory_adapter(if_type: u32, ip_flags: u32, if_flags: Option<u8>) -> bool {
    ip_flags & (IP_ADAPTER_IPV4_ENABLED | IP_ADAPTER_IPV6_ENABLED) != 0
        || (matches!(if_type, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211)
            && if_flags.is_some_and(|flags| {
                flags & (HARDWARE_INTERFACE | FILTER_INTERFACE) == HARDWARE_INTERFACE
            }))
}

fn is_virtual_adapter(if_type: u32, description: &str, hardware: Option<bool>) -> bool {
    matches!(
        if_type,
        IF_TYPE_TUNNEL | IF_TYPE_SOFTWARE_LOOPBACK | IF_TYPE_PPP
    ) || super::is_tunnel(description)
        || !hardware.unwrap_or_else(|| {
            !["hyper-v", "vmware", "virtualbox", "wi-fi direct"]
                .iter()
                .any(|driver| description.contains(driver))
        })
}

#[allow(non_upper_case_globals)]
fn ipv6_state(state: NL_DAD_STATE) -> Ipv6AddressState {
    match state {
        IpDadStatePreferred => Ipv6AddressState::Preferred,
        IpDadStateDeprecated => Ipv6AddressState::Deprecated,
        IpDadStateTentative => Ipv6AddressState::Tentative,
        IpDadStateDuplicate => Ipv6AddressState::Duplicate,
        IpDadStateInvalid => Ipv6AddressState::Invalid,
        _ => Ipv6AddressState::Unknown,
    }
}

#[allow(non_upper_case_globals)]
fn prefix_origin(origin: NL_PREFIX_ORIGIN) -> Ipv6Origin {
    match origin {
        IpPrefixOriginManual => Ipv6Origin::Manual,
        IpPrefixOriginWellKnown => Ipv6Origin::WellKnown,
        IpPrefixOriginDhcp => Ipv6Origin::Dhcp,
        IpPrefixOriginRouterAdvertisement => Ipv6Origin::RouterAdvertisement,
        IpPrefixOriginOther => Ipv6Origin::Other,
        _ => Ipv6Origin::Unknown,
    }
}

#[allow(non_upper_case_globals)]
fn suffix_origin(origin: NL_SUFFIX_ORIGIN) -> Ipv6Origin {
    match origin {
        IpSuffixOriginManual => Ipv6Origin::Manual,
        IpSuffixOriginWellKnown => Ipv6Origin::WellKnown,
        IpSuffixOriginDhcp => Ipv6Origin::Dhcp,
        IpSuffixOriginLinkLayerAddress => Ipv6Origin::LinkLayerAddress,
        IpSuffixOriginRandom => Ipv6Origin::Random,
        IpSuffixOriginOther => Ipv6Origin::Other,
        _ => Ipv6Origin::Unknown,
    }
}

#[test]
fn windows_ipv6_address_facts_map_without_guessing() {
    assert_eq!(ipv6_state(IpDadStatePreferred), Ipv6AddressState::Preferred);
    assert_eq!(
        ipv6_state(IpDadStateDeprecated),
        Ipv6AddressState::Deprecated
    );
    assert_eq!(ipv6_state(IpDadStateTentative), Ipv6AddressState::Tentative);
    assert_eq!(ipv6_state(IpDadStateDuplicate), Ipv6AddressState::Duplicate);
    assert_eq!(ipv6_state(IpDadStateInvalid), Ipv6AddressState::Invalid);
    assert_eq!(ipv6_state(-1), Ipv6AddressState::Unknown);
    assert_eq!(
        prefix_origin(IpPrefixOriginRouterAdvertisement),
        Ipv6Origin::RouterAdvertisement
    );
    assert_eq!(prefix_origin(IpPrefixOriginDhcp), Ipv6Origin::Dhcp);
    assert_eq!(suffix_origin(IpSuffixOriginDhcp), Ipv6Origin::Dhcp);
    assert_eq!(prefix_origin(IpPrefixOriginUnchanged), Ipv6Origin::Unknown);
    assert_eq!(suffix_origin(IpSuffixOriginRandom), Ipv6Origin::Random);
    assert_eq!(
        suffix_origin(IpSuffixOriginLinkLayerAddress),
        Ipv6Origin::LinkLayerAddress
    );
    assert_eq!(suffix_origin(IpSuffixOriginUnchanged), Ipv6Origin::Unknown);
    assert_eq!(
        Ipv6Lifetime::from_seconds(0xffff_ffff),
        Ipv6Lifetime::Infinite
    );
}

#[test]
fn every_reported_ipv6_address_has_one_detail_entry() {
    for adapter in interfaces().unwrap() {
        assert_eq!(
            adapter.ipv6_details.len(),
            adapter.ipv6.len(),
            "{}",
            adapter.name
        );
        for detail in &adapter.ipv6_details {
            assert!(adapter.ipv6.contains(&detail.address));
            assert!(detail.prefix_length.is_some());
        }
    }
}

pub(super) fn interfaces() -> Result<Vec<NetworkInterface>, AppError> {
    Ok(adapter_inventory()?
        .into_iter()
        .map(|adapter| adapter.interface)
        .collect())
}

pub(super) fn refresh_ipv6_policy(force: bool) {
    ipv6::refresh_policy(force);
}

struct AdapterEntry {
    interface: NetworkInterface,
    system_route_eligible: bool,
}

fn allows_system_route(if_type: u32, description: &str, virtual_adapter: bool) -> bool {
    // A Hyper-V management adapter can be the host's L3 endpoint on an external switch.
    !virtual_adapter || hyper_v_miniport(if_type, description)
}

fn hyper_v_miniport(if_type: u32, description: &str) -> bool {
    if_type == IF_TYPE_ETHERNET_CSMACD
        && description.starts_with("hyper-v virtual ethernet adapter")
}

#[test]
fn external_switch_port_and_host_adapter_have_distinct_roles() {
    let ethernet = IF_TYPE_ETHERNET_CSMACD;
    let hyper_v = "hyper-v virtual ethernet adapter #3";
    assert!(inventory_adapter(ethernet, 0, Some(1)));
    assert!(!inventory_adapter(ethernet, 0, Some(3)));
    assert!(inventory_adapter(
        ethernet,
        IP_ADAPTER_IPV4_ENABLED,
        Some(0)
    ));
    assert!(!is_virtual_adapter(
        ethernet,
        "realtek gaming controller",
        Some(true)
    ));
    assert!(is_virtual_adapter(ethernet, hyper_v, Some(false)));
    assert!(is_virtual_adapter(ethernet, hyper_v, None));
    assert!(allows_system_route(ethernet, hyper_v, true));
    assert!(!allows_system_route(ethernet, "mihomo", true));
}

fn adapter_addresses(flags: GET_ADAPTERS_ADDRESSES_FLAGS) -> Result<Vec<u64>, AppError> {
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
    let mut size = 16 * 1024u32;
    let mut storage = Vec::<u64>::new();
    for _ in 0..3 {
        if size > 16 * 1024 * 1024 {
            return Err(error(
                ErrorCode::Network,
                "Adapter snapshot exceeds safety limit",
            ));
        }
        storage.resize((size as usize).div_ceil(8), 0);
        // The buffer is aligned for IP_ADAPTER_ADDRESSES_LH. The linked
        // records share its allocation, so never resize it after success.
        let code = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC as u32,
                flags,
                ptr::null(),
                storage.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match code {
            ERROR_SUCCESS => return Ok(storage),
            ERROR_BUFFER_OVERFLOW => continue,
            _ => break,
        }
    }
    Err(error(
        ErrorCode::Network,
        "Native network interface enumeration failed",
    ))
}

/// Browser checks need only DNS presence on active adapters with IPv4 or
/// IPv6 enabled. Any address family with a non-empty DNS server list counts;
/// adapters that are down, disabled or not bound to IPv4/IPv6 do not.
/// Avoid querying WLAN/SSID, route tables, interface policy and per-adapter
/// registry settings on each scan.
pub(crate) fn has_dns_servers() -> Result<bool, AppError> {
    let storage = adapter_addresses(
        GAA_FLAG_SKIP_UNICAST
            | GAA_FLAG_SKIP_ANYCAST
            | GAA_FLAG_SKIP_MULTICAST
            | GAA_FLAG_SKIP_FRIENDLY_NAME,
    )?;
    // SAFETY: all records remain valid for the lifetime of this buffer.
    Ok(unsafe { dns_present(storage.as_ptr().cast()) })
}

// The caller keeps the adapter list and its nested DNS records alive.
unsafe fn dns_present(mut adapter: *const IP_ADAPTER_ADDRESSES_LH) -> bool {
    while let Some(row) = adapter.as_ref() {
        let active = row.OperStatus == IfOperStatusUp
            && row.Anonymous2.Flags & (IP_ADAPTER_IPV4_ENABLED | IP_ADAPTER_IPV6_ENABLED) != 0;
        if active {
            let mut server = row.FirstDnsServerAddress;
            while let Some(entry) = server.as_ref() {
                if socket_ip(entry.Address).is_some_and(|ip| !ip.is_unspecified()) {
                    return true;
                }
                server = entry.Next;
            }
        }
        adapter = row.Next;
    }
    false
}

#[test]
fn browser_dns_presence_accepts_either_family_and_skips_empty_records() {
    fn present(oper_status: i32, flags: u32, address: SOCKET_ADDRESS) -> bool {
        let mut server = IP_ADAPTER_DNS_SERVER_ADDRESS_XP {
            Address: address,
            ..Default::default()
        };
        let mut missing = IP_ADAPTER_DNS_SERVER_ADDRESS_XP {
            Next: &mut server,
            ..Default::default()
        };
        let mut active = IP_ADAPTER_ADDRESSES_LH {
            OperStatus: oper_status,
            Anonymous2: IP_ADAPTER_ADDRESSES_LH_1 { Flags: flags },
            FirstDnsServerAddress: &mut missing,
            ..Default::default()
        };
        let first = IP_ADAPTER_ADDRESSES_LH {
            Next: &mut active,
            ..Default::default()
        };
        unsafe { dns_present(&first) }
    }
    let empty = SOCKET_ADDRESS::default();
    let up = IfOperStatusUp;
    assert!(!present(up, IP_ADAPTER_IPV4_ENABLED, empty));
    let mut v4 = SOCKADDR_IN {
        sin_family: AF_INET,
        ..Default::default()
    };
    v4.sin_addr.S_un.S_addr = u32::from_ne_bytes(Ipv4Addr::LOCALHOST.octets());
    let v4_address = SOCKET_ADDRESS {
        lpSockaddr: ptr::from_mut(&mut v4).cast(),
        iSockaddrLength: size_of::<SOCKADDR_IN>() as i32,
    };
    assert!(present(up, IP_ADAPTER_IPV4_ENABLED, v4_address));
    let mut v6 = SOCKADDR_IN6 {
        sin6_family: AF_INET6,
        ..Default::default()
    };
    v6.sin6_addr.u.Byte = Ipv6Addr::LOCALHOST.octets();
    let v6_address = SOCKET_ADDRESS {
        lpSockaddr: ptr::from_mut(&mut v6).cast(),
        iSockaddrLength: size_of::<SOCKADDR_IN6>() as i32,
    };
    assert!(present(up, IP_ADAPTER_IPV6_ENABLED, v6_address));
    assert!(!present(up, 0, v6_address));
    assert!(!present(
        IfOperStatusDown,
        IP_ADAPTER_IPV6_ENABLED,
        v6_address
    ));
    assert!(!present(
        up,
        IP_ADAPTER_IPV6_ENABLED,
        SOCKET_ADDRESS {
            lpSockaddr: ptr::from_mut(&mut v6).cast(),
            iSockaddrLength: 1,
        }
    ));
}

fn adapter_inventory() -> Result<Vec<AdapterEntry>, AppError> {
    let storage = adapter_addresses(
        GAA_FLAG_INCLUDE_ALL_INTERFACES
            | GAA_FLAG_INCLUDE_GATEWAYS
            | GAA_FLAG_SKIP_ANYCAST
            | GAA_FLAG_SKIP_MULTICAST,
    )?;
    unsafe {
        let routes = ipv6::DefaultRoutes::read();
        let mut out = Vec::new();
        let mut row = storage.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while !row.is_null() {
            let a = &*row;
            row = a.Next;
            let flags = a.Anonymous2.Flags;
            let mut interface_row = MIB_IF_ROW2 {
                InterfaceLuid: a.Luid,
                ..MIB_IF_ROW2::default()
            };
            let interface_row =
                (GetIfEntry2Ex(MibIfEntryNormalWithoutStatistics, &mut interface_row) == 0)
                    .then_some(interface_row);
            let if_flags = interface_row
                .as_ref()
                .map(|row| row.InterfaceAndOperStatusFlags._bitfield);
            if !inventory_adapter(a.IfType, flags, if_flags) {
                continue;
            }
            let name = wide_string(a.FriendlyName);
            let description = wide_string(a.Description);
            let id = if a.AdapterName.is_null() {
                format!("luid-{}", a.Luid.Value)
            } else {
                CStr::from_ptr(a.AdapterName.cast())
                    .to_string_lossy()
                    .into_owned()
            };
            let mut ips = Vec::new();
            let mut ipv6 = Vec::new();
            let mut ipv6_details = Vec::new();
            let mut dhcp_address = false;
            let mut host_address = false;
            let mut unicast = a.FirstUnicastAddress;
            while !unicast.is_null() {
                let u = &*unicast;
                unicast = u.Next;
                let Some(address) = socket_ip(u.Address) else {
                    continue;
                };
                host_address |= ipv6::host_address(address, u.DadState, u.ValidLifetime, flags);
                match address {
                    IpAddr::V4(ip) => {
                        ips.push(ip);
                        dhcp_address |= u.PrefixOrigin == IpPrefixOriginDhcp
                            && !ip.is_unspecified()
                            && !ip.is_link_local();
                    }
                    IpAddr::V6(ip) => {
                        ipv6.push(ip);
                        ipv6_details.push(Ipv6AddressInfo {
                            address: ip,
                            prefix_length: Some(u.OnLinkPrefixLength),
                            state: ipv6_state(u.DadState),
                            prefix_origin: prefix_origin(u.PrefixOrigin),
                            suffix_origin: suffix_origin(u.SuffixOrigin),
                            preferred_lifetime: Ipv6Lifetime::from_seconds(u.PreferredLifetime),
                            valid_lifetime: Ipv6Lifetime::from_seconds(u.ValidLifetime),
                            temporary: u.Anonymous.Anonymous.Flags & IP_ADAPTER_ADDRESS_TRANSIENT
                                != 0,
                            scope: Ipv6Scope::of(ip),
                        });
                    }
                }
            }
            ipv6.sort_unstable();
            ipv6.dedup();
            ipv6_details.sort_unstable_by_key(|info| info.address);
            ipv6_details.dedup_by_key(|info| info.address);
            let mut servers = Vec::new();
            let mut server = a.FirstDnsServerAddress;
            while !server.is_null() {
                let entry = &*server;
                if let Some(ip) = socket_ip(entry.Address) {
                    if !servers.contains(&ip) {
                        servers.push(ip);
                    }
                }
                server = entry.Next;
            }
            let mut gateway = None;
            let mut g = a.FirstGatewayAddress;
            while !g.is_null() {
                gateway = ipv4((*g).Address.lpSockaddr);
                if gateway.is_some() {
                    break;
                }
                g = (*g).Next;
            }
            let wireless = a.IfType == IF_TYPE_IEEE80211;
            let ssid = if wireless { wifi_ssid(&a.Luid) } else { None };
            let description = description.to_ascii_lowercase();
            let virtual_adapter = is_virtual_adapter(
                a.IfType,
                &description,
                if_flags.map(|flags| flags & HARDWARE_INTERFACE != 0),
            );
            let alternate_adapter = virtual_adapter
                || !matches!(a.IfType, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211)
                || description.contains("bluetooth");
            let ipv4_mode = (flags & IP_ADAPTER_IPV4_ENABLED != 0).then_some({
                if flags & IP_ADAPTER_DHCP_ENABLED == 0 {
                    Ipv4Assignment::Manual
                } else if dhcp_address {
                    Ipv4Assignment::Dhcp
                } else {
                    Ipv4Assignment::AutoPending
                }
            });
            let dns = servers
                .iter()
                .filter_map(|ip| match ip {
                    IpAddr::V4(ip) => Some(*ip),
                    IpAddr::V6(_) => None,
                })
                .collect();
            let dns_config = DnsConfiguration {
                ipv4_mode: dns_mode(&id, false),
                ipv6_mode: dns_mode(&id, true),
                servers,
            };
            let index = interface_row
                .as_ref()
                .map_or(a.Anonymous1.Anonymous.IfIndex, |row| row.InterfaceIndex);
            let interface = NetworkInterface {
                id,
                name,
                index,
                ipv4: ips,
                gateway,
                up: a.OperStatus == IfOperStatusUp,
                wireless,
                ssid,
                virtual_adapter,
                alternate_adapter,
                dns,
                dns_config: Some(dns_config),
                ipv6,
                ipv6_details,
                ipv4_mode,
                ipv6_enabled: Some(flags & IP_ADAPTER_IPV6_ENABLED != 0),
                ipv6_maintenance: ipv6::maintenance_role(
                    a,
                    interface_row.as_ref(),
                    &description,
                    flags,
                    host_address,
                    routes
                        .as_ref()
                        .map(|routes| routes.contains(a.Luid.Value, flags)),
                ),
                ipv6_config: ipv6::configuration(index, flags & IP_ADAPTER_IPV6_ENABLED != 0),
            };
            out.push(AdapterEntry {
                interface,
                system_route_eligible: allows_system_route(a.IfType, &description, virtual_adapter),
            });
        }
        out.sort_by_key(|adapter| adapter.interface.index);
        Ok(out)
    }
}

// Resolve WLAN dynamically so Server/Core installations without Wireless LAN do not fail to load.
unsafe fn wifi_ssid(luid: &NET_LUID_LH) -> Option<String> {
    use windows_sys::Win32::{
        Foundation::{FreeLibrary, HMODULE},
        NetworkManagement::WiFi::{
            wlan_intf_opcode_current_connection, WLAN_CONNECTION_ATTRIBUTES,
        },
        System::LibraryLoader::*,
    };
    let dll = crate::windows::wide("wlanapi.dll");
    let library = LoadLibraryExW(dll.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
    if library.is_null() {
        return None;
    }
    struct Library(HMODULE);
    impl Drop for Library {
        fn drop(&mut self) {
            unsafe {
                FreeLibrary(self.0);
            }
        }
    }
    let _library = Library(library);
    type Open = unsafe extern "system" fn(u32, *const c_void, *mut u32, *mut HANDLE) -> u32;
    type Query = unsafe extern "system" fn(
        HANDLE,
        *const windows_sys::core::GUID,
        i32,
        *const c_void,
        *mut u32,
        *mut *mut c_void,
        *mut i32,
    ) -> u32;
    type Close = unsafe extern "system" fn(HANDLE, *const c_void) -> u32;
    type Free = unsafe extern "system" fn(*const c_void);
    let open: Open =
        std::mem::transmute(GetProcAddress(library, c"WlanOpenHandle".as_ptr().cast())?);
    let query: Query = std::mem::transmute(GetProcAddress(
        library,
        c"WlanQueryInterface".as_ptr().cast(),
    )?);
    let close: Close =
        std::mem::transmute(GetProcAddress(library, c"WlanCloseHandle".as_ptr().cast())?);
    let free: Free =
        std::mem::transmute(GetProcAddress(library, c"WlanFreeMemory".as_ptr().cast())?);
    let (mut version, mut handle) = (0, ptr::null_mut());
    if open(2, ptr::null(), &mut version, &mut handle) != 0 {
        return None;
    }
    let mut guid = std::mem::zeroed();
    if ConvertInterfaceLuidToGuid(luid, &mut guid) != 0 {
        close(handle, ptr::null());
        return None;
    }
    let (mut size, mut data, mut kind) = (0, ptr::null_mut(), 0);
    let code = query(
        handle,
        &guid,
        wlan_intf_opcode_current_connection,
        ptr::null(),
        &mut size,
        &mut data,
        &mut kind,
    );
    let result = if code == 0
        && !data.is_null()
        && size as usize >= std::mem::size_of::<WLAN_CONNECTION_ATTRIBUTES>()
    {
        let ssid = &(*data.cast::<WLAN_CONNECTION_ATTRIBUTES>())
            .wlanAssociationAttributes
            .dot11Ssid;
        let bytes = &ssid.ucSSID[..(ssid.uSSIDLength as usize).min(ssid.ucSSID.len())];
        Some(String::from_utf8_lossy(bytes).into_owned())
    } else {
        None
    };
    if !data.is_null() {
        free(data);
    }
    close(handle, ptr::null());
    result
}
pub(super) fn preferred_binding(target: Ipv4Addr) -> Result<Option<NetworkBinding>, AppError> {
    unsafe {
        let mut destination: SOCKADDR_INET = std::mem::zeroed();
        destination.Ipv4.sin_family = AF_INET;
        destination.Ipv4.sin_addr.S_un.S_addr = u32::from_ne_bytes(target.octets());
        let mut route: MIB_IPFORWARD_ROW2 = std::mem::zeroed();
        let mut source: SOCKADDR_INET = std::mem::zeroed();
        if GetBestRoute2(
            ptr::null(),
            0,
            ptr::null(),
            &destination,
            0,
            &mut route,
            &mut source,
        ) != 0
        {
            return Ok(None);
        }
        let Some(source_ip) = ipv4((&source as *const SOCKADDR_INET).cast()) else {
            return Ok(None);
        };
        let Some(entry) = adapter_inventory()?.into_iter().find(|entry| {
            let adapter = &entry.interface;
            entry.system_route_eligible
                && adapter.index == route.InterfaceIndex
                && adapter.up
                && adapter.ipv4.contains(&source_ip)
        }) else {
            return Ok(None);
        };
        if source_ip.is_unspecified() || source_ip.is_loopback() || source_ip.is_link_local() {
            return Ok(None);
        }
        Ok(Some(NetworkBinding {
            interface_id: entry.interface.id,
            interface_index: entry.interface.index,
            source_ip,
        }))
    }
}

pub(super) struct ChangeGuard {
    handle: HANDLE,
    sender: *mut watch::Sender<u64>,
}
// The registration API serializes cancellation with completion of callbacks.
unsafe impl Send for ChangeGuard {}
unsafe impl Sync for ChangeGuard {}
unsafe extern "system" fn changed(
    context: *const c_void,
    _: *const MIB_IPINTERFACE_ROW,
    _: MIB_NOTIFICATION_TYPE,
) {
    if !context.is_null() {
        let tx = &*context.cast::<watch::Sender<u64>>();
        tx.send_modify(|g| *g = g.wrapping_add(1));
    }
}
pub(super) fn subscribe(sender: watch::Sender<u64>) -> Result<ChangeGuard, AppError> {
    let sender = Box::into_raw(Box::new(sender));
    let mut handle = ptr::null_mut();
    let code = unsafe {
        NotifyIpInterfaceChange(AF_UNSPEC, Some(changed), sender.cast(), false, &mut handle)
    };
    if code != 0 {
        unsafe {
            drop(Box::from_raw(sender));
        }
        return Err(error(
            ErrorCode::Network,
            "Native network change registration failed; use polling",
        ));
    }
    Ok(ChangeGuard { handle, sender })
}
impl Drop for ChangeGuard {
    fn drop(&mut self) {
        unsafe {
            // Windows owns the callback context until cancellation succeeds.
            if CancelMibChangeNotify2(self.handle) == 0 {
                drop(Box::from_raw(self.sender));
            }
        }
    }
}
