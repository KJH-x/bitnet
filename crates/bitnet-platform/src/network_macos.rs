//! Native read-only route-table snapshot and routing-socket notifications.
use super::*;
use bitnet_core::{Ipv6AddressState, Ipv6Lifetime, Ipv6Origin};
use std::{
    ffi::{c_void, CString},
    net::IpAddr,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
};

const IN6_IFF_ANYCAST: libc::c_int = 0x001;
const IN6_IFF_TENTATIVE: libc::c_int = 0x002;
const IN6_IFF_DUPLICATED: libc::c_int = 0x004;
const IN6_IFF_DETACHED: libc::c_int = 0x008;
const IN6_IFF_DEPRECATED: libc::c_int = 0x010;
const IN6_IFF_AUTOCONF: libc::c_int = 0x040;
const IN6_IFF_TEMPORARY: libc::c_int = 0x080;
const IN6_IFF_DYNAMIC: libc::c_int = 0x100;
const IN6_IFF_OPTIMISTIC: libc::c_int = 0x200;

#[derive(Clone, Copy)]
#[repr(C)]
struct AddressLifetime {
    expires: libc::time_t,
    preferred_until: libc::time_t,
    valid: u32,
    preferred: u32,
}

// The LP64 XNU in6_ifreq carries a union as large as icmp6_ifstat,
// which has 34 u64 counters. Its full size is encoded in the ioctl.
#[repr(C)]
union AddressData {
    address: libc::sockaddr_in6,
    flags: libc::c_int,
    lifetime: AddressLifetime,
    _statistics: [u64; 34],
}

#[repr(C)]
struct AddressRequest {
    name: [libc::c_char; libc::IFNAMSIZ],
    data: AddressData,
}

const IN6_IFREQ_LEN: usize = std::mem::size_of::<AddressRequest>();
const _: () = assert!(IN6_IFREQ_LEN == 288);

const fn get_ipv6_ioctl(number: u8) -> libc::c_ulong {
    // Darwin _IOWR encodes the data size and the direction in the request.
    0xc000_0000
        | ((IN6_IFREQ_LEN as libc::c_ulong) << 16)
        | (b'i' as libc::c_ulong) << 8
        | number as libc::c_ulong
}

pub(super) fn ipv6_socket() -> Option<OwnedFd> {
    let raw = unsafe { libc::socket(libc::AF_INET6, libc::SOCK_DGRAM, 0) };
    if raw < 0 {
        return None;
    }
    let socket = unsafe { OwnedFd::from_raw_fd(raw) };
    (unsafe { libc::fcntl(raw, libc::F_SETFD, libc::FD_CLOEXEC) } == 0).then_some(socket)
}

pub(super) fn observe_ipv6(
    socket: &OwnedFd,
    name: &CStr,
    address: &libc::sockaddr_in6,
    info: &mut Ipv6AddressInfo,
) {
    let mut request: AddressRequest = unsafe { std::mem::zeroed() };
    let name = name.to_bytes_with_nul();
    if name.len() > request.name.len() {
        return;
    }
    for (dest, byte) in request.name.iter_mut().zip(name) {
        *dest = *byte as libc::c_char;
    }
    request.data.address = *address;
    // SIOCGIFAFLAG_IN6 and SIOCGIFALIFETIME_IN6, as used by Apple's ifconfig.
    if unsafe { libc::ioctl(socket.as_raw_fd(), get_ipv6_ioctl(73), &mut request) } == 0 {
        let flags = unsafe { request.data.flags };
        info.state = ipv6_state(flags);
        info.temporary = flags & IN6_IFF_TEMPORARY != 0;
        if flags & IN6_IFF_DYNAMIC != 0 {
            info.prefix_origin = Ipv6Origin::Dhcp;
            info.suffix_origin = Ipv6Origin::Dhcp;
        } else if flags & IN6_IFF_AUTOCONF != 0 {
            info.prefix_origin = Ipv6Origin::RouterAdvertisement;
        }
        if info.temporary {
            info.suffix_origin = Ipv6Origin::Random;
        }
    }
    request.data.address = *address;
    if unsafe { libc::ioctl(socket.as_raw_fd(), get_ipv6_ioctl(81), &mut request) } == 0 {
        let lifetime = unsafe { request.data.lifetime };
        let now = unsafe { libc::time(ptr::null_mut()) };
        if now >= 0 {
            info.preferred_lifetime = macos_lifetime(lifetime.preferred_until, now);
            info.valid_lifetime = macos_lifetime(lifetime.expires, now);
            if info.state == Ipv6AddressState::Preferred {
                if info.valid_lifetime == Ipv6Lifetime::Seconds(0) {
                    info.state = Ipv6AddressState::Invalid;
                } else if info.preferred_lifetime == Ipv6Lifetime::Seconds(0) {
                    info.state = Ipv6AddressState::Deprecated;
                }
            }
        }
    }
}

fn ipv6_state(flags: libc::c_int) -> Ipv6AddressState {
    if flags & IN6_IFF_DUPLICATED != 0 {
        Ipv6AddressState::Duplicate
    } else if flags & (IN6_IFF_TENTATIVE | IN6_IFF_OPTIMISTIC) != 0 {
        Ipv6AddressState::Tentative
    } else if flags & (IN6_IFF_DETACHED | IN6_IFF_ANYCAST) != 0 {
        Ipv6AddressState::Invalid
    } else if flags & IN6_IFF_DEPRECATED != 0 {
        Ipv6AddressState::Deprecated
    } else {
        Ipv6AddressState::Preferred
    }
}

fn macos_lifetime(expires: libc::time_t, now: libc::time_t) -> Ipv6Lifetime {
    if expires == 0 {
        Ipv6Lifetime::Infinite
    } else {
        let remaining = expires.saturating_sub(now).clamp(0, i64::from(u32::MAX));
        Ipv6Lifetime::Seconds(remaining as u32)
    }
}

type CfRef = *const c_void;
const CF_UTF8: u32 = 0x0800_0100;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: CfRef);
    fn CFGetTypeID(value: CfRef) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFStringCreateWithCString(
        allocator: CfRef,
        bytes: *const libc::c_char,
        encoding: u32,
    ) -> CfRef;
    fn CFStringGetCString(value: CfRef, buf: *mut libc::c_char, size: isize, encoding: u32) -> u8;
    fn CFArrayGetCount(array: CfRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CfRef, index: isize) -> CfRef;
    fn CFDictionaryGetValue(dict: CfRef, key: CfRef) -> CfRef;
}

#[link(name = "SystemConfiguration", kind = "framework")]
unsafe extern "C" {
    fn SCDynamicStoreCopyKeyList(store: CfRef, pattern: CfRef) -> CfRef;
    fn SCDynamicStoreCopyValue(store: CfRef, key: CfRef) -> CfRef;
}

#[link(name = "CoreWLAN", kind = "framework")]
unsafe extern "C" {
    #[link_name = "OBJC_CLASS_$_CWWiFiClient"]
    static CW_WIFI_CLIENT: c_void;
}

#[link(name = "objc")]
unsafe extern "C" {
    fn sel_registerName(name: *const libc::c_char) -> CfRef;
    fn objc_autoreleasePoolPush() -> CfRef;
    fn objc_autoreleasePoolPop(pool: CfRef);
    fn objc_msgSend();
}

struct AutoreleasePool(CfRef);
impl Drop for AutoreleasePool {
    fn drop(&mut self) {
        unsafe { objc_autoreleasePoolPop(self.0) };
    }
}

/// A CoreWLAN method taking no arguments and returning a borrowed ObjC object.
unsafe fn objc_object(receiver: CfRef, selector: &CStr) -> CfRef {
    let send = unsafe {
        std::mem::transmute::<unsafe extern "C" fn(), unsafe extern "C" fn(CfRef, CfRef) -> CfRef>(
            objc_msgSend,
        )
    };
    unsafe { send(receiver, sel_registerName(selector.as_ptr())) }
}

pub(super) fn set_wifi_interfaces(interfaces: &mut BTreeMap<String, NetworkInterface>) {
    let _pool = AutoreleasePool(unsafe { objc_autoreleasePoolPush() });
    let client = unsafe { objc_object((&raw const CW_WIFI_CLIENT).cast(), c"sharedWiFiClient") };
    let wifi = unsafe { objc_object(client, c"interfaces") };
    if wifi.is_null() || unsafe { CFGetTypeID(wifi) != CFArrayGetTypeID() } {
        return;
    }
    for index in 0..unsafe { CFArrayGetCount(wifi) } {
        let device = unsafe { CFArrayGetValueAtIndex(wifi, index) };
        if let Some(name) = cf_string(unsafe { objc_object(device, c"interfaceName") }) {
            if let Some(interface) = interfaces.get_mut(&name) {
                interface.wireless = true;
                if interface.up {
                    // Location authorization and current association determine
                    // whether CoreWLAN returns an SSID.
                    interface.ssid = cf_string(unsafe { objc_object(device, c"ssid") })
                        .filter(|ssid| !ssid.is_empty());
                }
            }
        }
    }
}

struct CfOwned(CfRef);
impl CfOwned {
    fn new(value: CfRef) -> Option<Self> {
        if value.is_null() {
            None
        } else {
            Some(Self(value))
        }
    }

    fn string(value: &CStr) -> Option<Self> {
        Self::new(unsafe { CFStringCreateWithCString(ptr::null(), value.as_ptr(), CF_UTF8) })
    }
}

impl Drop for CfOwned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) };
    }
}

fn cf_string(value: CfRef) -> Option<String> {
    if value.is_null() || unsafe { CFGetTypeID(value) != CFStringGetTypeID() } {
        return None;
    }
    let mut buf = [0_u8; 1024];
    if unsafe { CFStringGetCString(value, buf.as_mut_ptr().cast(), buf.len() as isize, CF_UTF8) }
        == 0
    {
        return None;
    }
    Some(
        CStr::from_bytes_until_nul(&buf)
            .ok()?
            .to_str()
            .ok()?
            .to_owned(),
    )
}

fn cf_strings(array: CfRef) -> Vec<String> {
    if array.is_null() || unsafe { CFGetTypeID(array) != CFArrayGetTypeID() } {
        return Vec::new();
    }
    (0..unsafe { CFArrayGetCount(array) })
        .filter_map(|index| cf_string(unsafe { CFArrayGetValueAtIndex(array, index) }))
        .collect()
}

fn store_value(key: &str) -> Option<CfOwned> {
    let key = CfOwned::string(&CString::new(key).ok()?)?;
    let value = CfOwned::new(unsafe { SCDynamicStoreCopyValue(ptr::null(), key.0) })?;
    (unsafe { CFGetTypeID(value.0) == CFDictionaryGetTypeID() }).then_some(value)
}

fn dns_by_interface() -> Option<BTreeMap<String, Vec<IpAddr>>> {
    let pattern = CfOwned::string(c"^State:/Network/Service/[^/]+/DNS$")?;
    let keys = CfOwned::new(unsafe { SCDynamicStoreCopyKeyList(ptr::null(), pattern.0) })?;
    let ifname = CfOwned::string(c"InterfaceName")?;
    let servers = CfOwned::string(c"ServerAddresses")?;
    let mut dns = BTreeMap::<String, Vec<IpAddr>>::new();
    let mut keys = cf_strings(keys.0);
    keys.sort_unstable();
    for key in keys {
        let Some((service, _)) = key.rsplit_once('/') else {
            continue;
        };
        let mut interfaces = ["IPv4", "IPv6"].into_iter().filter_map(|family| {
            let value = store_value(&format!("{service}/{family}"))?;
            cf_string(unsafe { CFDictionaryGetValue(value.0, ifname.0) })
        });
        let Some(interface) = interfaces.next() else {
            continue;
        };
        if interfaces.any(|other| other != interface) {
            continue;
        }
        let Some(value) = store_value(&key) else {
            continue;
        };
        let addresses = cf_strings(unsafe { CFDictionaryGetValue(value.0, servers.0) });
        let current = dns.entry(interface).or_default();
        for address in addresses {
            let address = address.split('%').next().and_then(|text| text.parse().ok());
            if let Some(address) = address.filter(|ip| !current.contains(ip)) {
                current.push(address);
            }
        }
    }
    Some(dns)
}

pub(super) fn set_interface_dns(interfaces: &mut BTreeMap<String, NetworkInterface>) {
    for (name, servers) in dns_by_interface().unwrap_or_default() {
        if let Some(interface) = interfaces.get_mut(&name).filter(|_| !servers.is_empty()) {
            interface.dns = servers
                .iter()
                .filter_map(|server| match server {
                    IpAddr::V4(address) => Some(*address),
                    IpAddr::V6(_) => None,
                })
                .collect();
            interface.dns_config = Some(bitnet_core::DnsConfiguration {
                servers,
                ..Default::default()
            });
        }
    }
}

pub(super) fn gateways() -> Vec<(u32, Ipv4Addr)> {
    let mut mib = [
        libc::CTL_NET,
        libc::PF_ROUTE,
        0,
        libc::AF_INET,
        libc::NET_RT_DUMP,
        0,
    ];
    let mut needed = 0usize;
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as u32,
            ptr::null_mut(),
            &mut needed,
            ptr::null_mut(),
            0,
        )
    } != 0
        || needed > 4 * 1024 * 1024
    {
        return Vec::new();
    }
    let mut data = vec![0u8; needed];
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as u32,
            data.as_mut_ptr().cast(),
            &mut needed,
            ptr::null_mut(),
            0,
        )
    } != 0
        || needed > data.len()
    {
        return Vec::new();
    }
    parse_gateways(&data[..needed])
}
fn parse_gateways(mut data: &[u8]) -> Vec<(u32, Ipv4Addr)> {
    let mut found = Vec::new();
    let header_size = std::mem::size_of::<libc::rt_msghdr>();
    while data.len() >= header_size {
        let header = unsafe { ptr::read_unaligned(data.as_ptr().cast::<libc::rt_msghdr>()) };
        let length = header.rtm_msglen as usize;
        if length < header_size || length > data.len() {
            break;
        }
        let message = &data[header_size..length];
        data = &data[length..];
        if header.rtm_version as i32 != libc::RTM_VERSION
            || header.rtm_flags & (libc::RTF_UP | libc::RTF_GATEWAY)
                != libc::RTF_UP | libc::RTF_GATEWAY
            || header.rtm_flags & (libc::RTF_REJECT | libc::RTF_BLACKHOLE | libc::RTF_HOST) != 0
        {
            continue;
        }
        let (mut destination, mut gateway, mut nonzero_mask, mut cursor, mut valid) =
            (None, None, false, 0usize, true);
        for index in 0..libc::RTAX_MAX {
            if header.rtm_addrs & (1 << index) == 0 {
                continue;
            }
            if cursor + 2 > message.len() {
                valid = false;
                break;
            }
            let size = message[cursor] as usize;
            // Darwin route sockaddr records align to uint32_t, including zero-length masks.
            let advance = size.max(1).div_ceil(4) * 4;
            if cursor + advance > message.len() {
                valid = false;
                break;
            }
            let address = &message[cursor..cursor + size];
            if index == libc::RTAX_NETMASK {
                nonzero_mask = address.get(2..).is_some_and(|b| b.iter().any(|b| *b != 0));
            }
            if size >= 8 && address[1] as i32 == libc::AF_INET {
                let ip = Ipv4Addr::new(address[4], address[5], address[6], address[7]);
                if index == libc::RTAX_DST {
                    destination = Some(ip);
                }
                if index == libc::RTAX_GATEWAY {
                    gateway = Some(ip);
                }
            }
            cursor += advance;
        }
        if valid && destination == Some(Ipv4Addr::UNSPECIFIED) && !nonzero_mask {
            if let Some(ip) = gateway.filter(|ip| !ip.is_unspecified() && !ip.is_loopback()) {
                found.push((u32::from(header.rtm_index), ip));
            }
        }
    }
    found
}
fn fallback(sender: watch::Sender<u64>) -> ChangeGuard {
    ChangeGuard {
        stop: Arc::new(AtomicBool::new(false)),
        _polling_keepalive: Some(sender),
        polling_only: true,
    }
}
pub(super) fn subscribe(sender: watch::Sender<u64>) -> Result<ChangeGuard, AppError> {
    let raw = unsafe { libc::socket(libc::AF_ROUTE, libc::SOCK_RAW, libc::AF_UNSPEC) };
    if raw < 0 {
        return Ok(fallback(sender));
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let timeout = libc::timeval {
        tv_sec: 1,
        tv_usec: 0,
    };
    if unsafe { libc::fcntl(raw, libc::F_SETFD, libc::FD_CLOEXEC) } != 0
        || unsafe {
            libc::setsockopt(
                raw,
                libc::SOL_SOCKET,
                libc::SO_RCVTIMEO,
                (&timeout as *const libc::timeval).cast(),
                std::mem::size_of_val(&timeout) as u32,
            )
        } != 0
    {
        return Ok(fallback(sender));
    }
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let keepalive = sender.clone();
    std::thread::Builder::new()
        .name("bitnet-route".into())
        .spawn(move || {
            let mut data = [0u8; 8192];
            while !flag.load(Ordering::Acquire) {
                let length =
                    unsafe { libc::recv(fd.as_raw_fd(), data.as_mut_ptr().cast(), data.len(), 0) };
                if length >= 4 {
                    if matches!(
                        data[3] as i32,
                        libc::RTM_ADD
                            | libc::RTM_DELETE
                            | libc::RTM_CHANGE
                            | libc::RTM_NEWADDR
                            | libc::RTM_DELADDR
                            | libc::RTM_IFINFO
                    ) {
                        sender.send_modify(|g| *g = g.wrapping_add(1));
                    }
                } else if length == 0
                    || (length < 0
                        && !matches!(
                            std::io::Error::last_os_error().kind(),
                            std::io::ErrorKind::WouldBlock
                                | std::io::ErrorKind::TimedOut
                                | std::io::ErrorKind::Interrupted
                        ))
                {
                    break;
                }
            }
        })
        .map_err(io_error)?;
    Ok(ChangeGuard {
        stop,
        _polling_keepalive: Some(keepalive),
        polling_only: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_truncated_route_messages_without_panicking() {
        for size in 0..512 {
            assert!(parse_gateways(&vec![0; size]).is_empty());
        }
    }
    #[test]
    fn parses_only_default_gateway_and_rejects_each_truncated_prefix() {
        let mut header: libc::rt_msghdr = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of_val(&header);
        header.rtm_msglen = (size + 36) as u16;
        header.rtm_version = libc::RTM_VERSION as u8;
        header.rtm_flags = libc::RTF_UP | libc::RTF_GATEWAY;
        header.rtm_index = 7;
        header.rtm_addrs = libc::RTA_DST | libc::RTA_GATEWAY | libc::RTA_NETMASK;
        let mut message = unsafe {
            std::slice::from_raw_parts((&header as *const libc::rt_msghdr).cast::<u8>(), size)
        }
        .to_vec();
        message.extend([
            16,
            libc::AF_INET as u8,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ]);
        message.extend([
            16,
            libc::AF_INET as u8,
            0,
            0,
            10,
            0,
            0,
            1,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ]);
        message.extend([0, 0, 0, 0]);
        assert_eq!(
            parse_gateways(&message),
            vec![(7, Ipv4Addr::new(10, 0, 0, 1))]
        );
        for prefix in 0..message.len() {
            assert!(parse_gateways(&message[..prefix]).is_empty());
        }
    }
}
