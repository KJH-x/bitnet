use super::*;
use crate::io_error;
use bitnet_core::{Ipv6AddressInfo, Ipv6Scope};
use std::{
    collections::BTreeMap,
    ffi::CStr,
    net::Ipv6Addr,
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
#[cfg(target_os = "linux")]
#[path = "network_linux.rs"]
mod linux;
#[cfg(target_os = "macos")]
#[path = "network_macos.rs"]
mod macos;

pub(super) fn interfaces() -> Result<Vec<NetworkInterface>, AppError> {
    #[cfg(target_os = "linux")]
    let ipv6_evidence = linux::ipv6_addresses().unwrap_or_default();
    #[cfg(target_os = "linux")]
    let software_links = linux::virtual_links().unwrap_or_default();
    #[cfg(target_os = "macos")]
    let ipv6_socket = macos::ipv6_socket();
    unsafe {
        let mut head = ptr::null_mut();
        if libc::getifaddrs(&mut head) != 0 {
            return Err(io_error(std::io::Error::last_os_error()));
        }
        struct Addresses(*mut libc::ifaddrs);
        impl Drop for Addresses {
            fn drop(&mut self) {
                unsafe { libc::freeifaddrs(self.0) }
            }
        }
        let _guard = Addresses(head);
        let mut row = head;
        let mut out = BTreeMap::<String, NetworkInterface>::new();
        while !row.is_null() {
            let a = &*row;
            let name = CStr::from_ptr(a.ifa_name).to_string_lossy().into_owned();
            let index = libc::if_nametoindex(a.ifa_name);
            let item = out.entry(name.clone()).or_insert_with(|| NetworkInterface {
                id: name.clone(),
                name: name.clone(),
                index,
                ipv4: Vec::new(),
                gateway: None,
                up: a.ifa_flags & libc::IFF_UP as u32 != 0
                    && a.ifa_flags & libc::IFF_RUNNING as u32 != 0,
                wireless: wireless(&name),
                ssid: None,
                virtual_adapter: a.ifa_flags & libc::IFF_LOOPBACK as u32 != 0
                    || super::is_tunnel(&name),
                alternate_adapter: false,
                dns: Vec::new(),
                dns_config: None,
                ipv6: Vec::new(),
                ipv6_details: Vec::new(),
                ipv4_mode: None,
                ipv6_enabled: None,
                ipv6_config: Default::default(),
                ipv6_maintenance: Default::default(),
            });
            if !a.ifa_addr.is_null() {
                match (*a.ifa_addr).sa_family as i32 {
                    libc::AF_INET => {
                        let ip = Ipv4Addr::from(
                            (*a.ifa_addr.cast::<libc::sockaddr_in>())
                                .sin_addr
                                .s_addr
                                .to_ne_bytes(),
                        );
                        if !item.ipv4.contains(&ip) {
                            item.ipv4.push(ip);
                        }
                    }
                    libc::AF_INET6 => {
                        let address = &*a.ifa_addr.cast::<libc::sockaddr_in6>();
                        let ip = Ipv6Addr::from(address.sin6_addr.s6_addr);
                        if !item.ipv6.contains(&ip) {
                            item.ipv6.push(ip);
                            let mut info = Ipv6AddressInfo {
                                prefix_length: ipv6_prefix_length(a.ifa_netmask),
                                scope: Ipv6Scope::of(ip),
                                ..Ipv6AddressInfo::unknown(ip)
                            };
                            #[cfg(target_os = "linux")]
                            if let Some(evidence) = ipv6_evidence.get(&(index, ip)) {
                                info = evidence.clone();
                            }
                            #[cfg(target_os = "macos")]
                            if let Some(socket) = &ipv6_socket {
                                macos::observe_ipv6(
                                    socket,
                                    CStr::from_ptr(a.ifa_name),
                                    address,
                                    &mut info,
                                );
                            }
                            item.ipv6_details.push(info);
                        }
                        item.ipv6_enabled = Some(true);
                    }
                    _ => {}
                }
            }
            row = a.ifa_next;
        }
        for item in out.values_mut() {
            item.ipv6.sort_unstable();
            item.ipv6.dedup();
            item.ipv6_details.sort_unstable_by_key(|info| info.address);
            item.ipv6_details.dedup_by_key(|info| info.address);
            #[cfg(target_os = "linux")]
            {
                item.virtual_adapter |= software_links.contains(&item.index);
                if let Some(enabled) = linux_ipv6_enabled(&item.name) {
                    item.ipv6_enabled = Some(enabled);
                }
            }
        }
        #[cfg(target_os = "linux")]
        {
            let mut all = routes()?;
            all.sort_by_key(|r| r.metric);
            for r in all {
                if r.mask == 0 && r.gateway != 0 {
                    if let Some(item) = out.get_mut(&r.name) {
                        if item.gateway.is_none() {
                            item.gateway = Some(Ipv4Addr::from(r.gateway.to_le_bytes()));
                        }
                    }
                }
            }
        }
        #[cfg(target_os = "linux")]
        {
            let wifi = linux::wifi_interfaces().unwrap_or_default();
            for item in out.values_mut() {
                if let Some(ssid) = wifi.get(&item.index) {
                    item.wireless = true;
                    let carrier = std::path::Path::new("/sys/class/net")
                        .join(&item.name)
                        .join("carrier");
                    if item.up
                        && std::fs::read_to_string(carrier).is_ok_and(|value| value.trim() == "1")
                    {
                        item.ssid.clone_from(ssid);
                    }
                } else if item.wireless && item.up {
                    item.ssid = linux_ssid(&item.name);
                }
            }
        }
        #[cfg(target_os = "macos")]
        for (index, gateway) in macos::gateways() {
            if let Some(item) = out.values_mut().find(|i| i.index == index) {
                if item.gateway.is_none() {
                    item.gateway = Some(gateway);
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            macos::set_interface_dns(&mut out);
            macos::set_wifi_interfaces(&mut out);
        }
        Ok(out.into_values().collect())
    }
}
unsafe fn ipv6_prefix_length(netmask: *const libc::sockaddr) -> Option<u8> {
    if netmask.is_null() || (*netmask).sa_family as i32 != libc::AF_INET6 {
        return None;
    }
    let bytes = (*netmask.cast::<libc::sockaddr_in6>()).sin6_addr.s6_addr;
    let mut prefix = 0_u8;
    let mut trailing_zero = false;
    for byte in bytes {
        for bit in (0..8).rev() {
            if byte & (1 << bit) == 0 {
                trailing_zero = true;
            } else if trailing_zero {
                return None;
            } else {
                prefix += 1;
            }
        }
    }
    Some(prefix)
}

#[cfg(target_os = "linux")]
fn linux_ipv6_enabled(name: &str) -> Option<bool> {
    let path = std::path::Path::new("/proc/sys/net/ipv6/conf")
        .join(name)
        .join("disable_ipv6");
    match std::fs::read_to_string(path).ok()?.trim() {
        "0" => Some(true),
        "1" => Some(false),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn linux_ssid(name: &str) -> Option<String> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WirelessPoint {
        pointer: *mut libc::c_void,
        length: u16,
        flags: u16,
    }
    #[repr(C)]
    union WirelessData {
        point: WirelessPoint,
        mode: u32,
        padding: [u8; 16],
    }
    #[repr(C)]
    struct WirelessRequest {
        name: [libc::c_char; libc::IFNAMSIZ],
        data: WirelessData,
    }
    if name.len() >= libc::IFNAMSIZ {
        return None;
    }
    let raw = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
    if raw < 0 {
        return None;
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let mut ssid = [0u8; 33];
    let mut request = WirelessRequest {
        name: [0; libc::IFNAMSIZ],
        data: WirelessData { padding: [0; 16] },
    };
    for (dst, src) in request.name.iter_mut().zip(name.bytes()) {
        *dst = src as libc::c_char;
    }
    // SIOCGIWMODE, IW_MODE_INFRA (managed station).
    if unsafe { libc::ioctl(fd.as_raw_fd(), 0x8B07 as libc::c_ulong, &mut request) } < 0
        || unsafe { request.data.mode } != 2
    {
        return None;
    }
    request.data.point = WirelessPoint {
        pointer: ssid.as_mut_ptr().cast(),
        length: 32,
        flags: 0,
    };
    // Wireless Extensions SIOCGIWESSID is read-only; unsupported/permission-denied drivers return None.
    if unsafe { libc::ioctl(fd.as_raw_fd(), 0x8B1B as libc::c_ulong, &mut request) } < 0 {
        return None;
    }
    let length = unsafe { request.data.point.length as usize }.min(32);
    let bytes = &ssid[..length];
    let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    if bytes.is_empty() {
        None
    } else {
        String::from_utf8(bytes.to_vec()).ok()
    }
}
fn wireless(name: &str) -> bool {
    #[cfg(target_os = "linux")]
    {
        std::path::Path::new("/sys/class/net")
            .join(name)
            .join("wireless")
            .exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = name;
        false
    }
}
#[cfg(target_os = "linux")]
struct Route {
    name: String,
    gateway: u32,
    mask: u32,
    metric: u32,
}
#[cfg(target_os = "linux")]
fn routes() -> Result<Vec<Route>, AppError> {
    let text = std::fs::read_to_string("/proc/net/route").map_err(io_error)?;
    let mut rows = Vec::new();
    for line in text.lines().skip(1) {
        let p = line.split_whitespace().collect::<Vec<_>>();
        if p.len() < 8 {
            continue;
        }
        let parse = |i| u32::from_str_radix(p[i], 16).ok();
        if let (Some(gateway), Some(flags), Some(mask), Ok(metric)) =
            (parse(2), parse(3), parse(7), p[6].parse::<u32>())
        {
            if flags & 1 != 0 && flags & 0x200 == 0 {
                rows.push(Route {
                    name: p[0].into(),
                    gateway,
                    mask,
                    metric,
                });
            }
        }
    }
    Ok(rows)
}
pub(super) fn preferred_binding(target: Ipv4Addr) -> Result<Option<NetworkBinding>, AppError> {
    #[cfg(target_os = "linux")]
    {
        // Check the kernel's destination lookup against source selection. UDP
        // connect chooses a source without transmitting a packet.
        let Some((index, preferred_source)) = linux::route_to(target).ok().flatten() else {
            return Ok(None);
        };
        let Some(iface) = interfaces()?
            .into_iter()
            .find(|i| i.index == index && i.up && !i.virtual_adapter)
        else {
            return Ok(None);
        };
        let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(io_error)?;
        if socket.connect((target, 9)).is_err() {
            return Ok(None);
        }
        let std::net::IpAddr::V4(source_ip) = socket.local_addr().map_err(io_error)?.ip() else {
            return Ok(None);
        };
        if !iface.ipv4.contains(&source_ip)
            || preferred_source.is_some_and(|preferred| preferred != source_ip)
            || source_ip.is_link_local()
            || source_ip.is_loopback()
            || source_ip.is_unspecified()
        {
            return Ok(None);
        }
        Ok(Some(NetworkBinding {
            interface_id: iface.id,
            interface_index: iface.index,
            source_ip,
        }))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(io_error)?;
        if socket.connect((target, 9)).is_err() {
            return Ok(None);
        }
        let std::net::IpAddr::V4(source_ip) = socket.local_addr().map_err(io_error)?.ip() else {
            return Ok(None);
        };
        if source_ip.is_loopback() || source_ip.is_link_local() || source_ip.is_unspecified() {
            return Ok(None);
        }
        let mut candidates = interfaces()?
            .into_iter()
            .filter(|i| i.up && !i.virtual_adapter && i.ipv4.contains(&source_ip));
        let Some(interface) = candidates.next() else {
            return Ok(None);
        };
        if candidates.next().is_some() {
            return Ok(None);
        }
        Ok(Some(NetworkBinding {
            interface_id: interface.id,
            interface_index: interface.index,
            source_ip,
        }))
    }
}
pub(super) struct ChangeGuard {
    stop: Arc<AtomicBool>,
    _polling_keepalive: Option<watch::Sender<u64>>,
    polling_only: bool,
}
pub(super) fn polling_only(guard: &ChangeGuard) -> bool {
    guard.polling_only
}
impl Drop for ChangeGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
pub(super) fn subscribe(sender: watch::Sender<u64>) -> Result<ChangeGuard, AppError> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        let raw = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_RAW | libc::SOCK_CLOEXEC,
                libc::NETLINK_ROUTE,
            )
        };
        if raw < 0 {
            return Err(io_error(std::io::Error::last_os_error()));
        }
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let mut address: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        address.nl_family = libc::AF_NETLINK as u16;
        address.nl_groups = 1 | 0x10 | 0x40 | 0x100 | 0x400;
        if unsafe {
            libc::bind(
                fd.as_raw_fd(),
                (&address as *const libc::sockaddr_nl).cast(),
                std::mem::size_of_val(&address) as u32,
            )
        } != 0
        {
            return Err(io_error(std::io::Error::last_os_error()));
        }
        let timeout = libc::timeval {
            tv_sec: 1,
            tv_usec: 0,
        };
        if unsafe {
            libc::setsockopt(
                fd.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_RCVTIMEO,
                (&timeout as *const libc::timeval).cast(),
                std::mem::size_of_val(&timeout) as u32,
            )
        } != 0
        {
            return Err(io_error(std::io::Error::last_os_error()));
        }
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::Builder::new()
            .name("bitnet-netlink".into())
            .spawn(move || {
                let mut buf = [0u8; 8192];
                while !flag.load(Ordering::Acquire) {
                    let n = unsafe {
                        libc::recv(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0)
                    };
                    if n > 0 {
                        sender.send_modify(|g| *g = g.wrapping_add(1));
                    } else if n == 0 {
                        break;
                    } else {
                        let cause = std::io::Error::last_os_error();
                        if !matches!(
                            cause.kind(),
                            std::io::ErrorKind::WouldBlock
                                | std::io::ErrorKind::TimedOut
                                | std::io::ErrorKind::Interrupted
                        ) {
                            break;
                        }
                    }
                }
            })
            .map_err(io_error)?;
        Ok(ChangeGuard {
            stop,
            _polling_keepalive: None,
            polling_only: false,
        })
    }
    #[cfg(target_os = "macos")]
    {
        macos::subscribe(sender)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Ok(ChangeGuard {
            stop: Arc::new(AtomicBool::new(false)),
            _polling_keepalive: Some(sender),
            polling_only: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_snapshot_is_structurally_valid() {
        for n in interfaces().unwrap() {
            assert!(!n.id.is_empty());
            assert!(!n.name.is_empty());
        }
    }

    #[test]
    fn prefix_length_comes_only_from_a_contiguous_netmask() {
        let netmask = |bytes: [u8; 16]| {
            let mut address: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
            address.sin6_family = libc::AF_INET6 as libc::sa_family_t;
            address.sin6_addr.s6_addr = bytes;
            address
        };
        let length = |bytes: [u8; 16]| unsafe {
            ipv6_prefix_length((&netmask(bytes) as *const libc::sockaddr_in6).cast())
        };
        let mut host = [0_u8; 16];
        assert_eq!(length(host), Some(0));
        host[..8].fill(0xff);
        assert_eq!(length(host), Some(64));
        host.fill(0xff);
        assert_eq!(length(host), Some(128));
        let mut sparse = [0_u8; 16];
        sparse[0] = 0xff;
        sparse[2] = 0xff;
        assert_eq!(length(sparse), None);
        assert_eq!(unsafe { ipv6_prefix_length(ptr::null()) }, None);
    }
}
