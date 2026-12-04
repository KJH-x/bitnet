//! Read-only rtnetlink queries. Each socket carries a single request.
use super::*;
use bitnet_core::{Ipv6AddressState, Ipv6Lifetime, Ipv6Origin, Ipv6Scope};
use std::{
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
};

const SEQUENCE: u32 = 1;
const HEADER_LEN: usize = 16;
const IFA_PROTO: u16 = 11;
const GENL_ID_CTRL: u16 = 16;
const CTRL_CMD_GETFAMILY: u8 = 3;
const CTRL_ATTR_FAMILY_ID: u16 = 1;
const CTRL_ATTR_FAMILY_NAME: u16 = 2;
const NL80211_CMD_GET_INTERFACE: u8 = 5;
const NL80211_CMD_NEW_INTERFACE: u8 = 7;
const NL80211_ATTR_IFINDEX: u16 = 3;
const NL80211_ATTR_IFTYPE: u16 = 5;
const NL80211_ATTR_SSID: u16 = 52;
const NL80211_IFTYPE_STATION: u32 = 2;

pub(super) fn ipv6_addresses() -> io::Result<BTreeMap<(u32, Ipv6Addr), Ipv6AddressInfo>> {
    let mut addresses = BTreeMap::new();
    let request = [libc::AF_INET6 as u8, 0, 0, 0, 0, 0, 0, 0];
    query(
        libc::NETLINK_ROUTE,
        libc::RTM_GETADDR,
        &request,
        true,
        |kind, data| {
            if kind == libc::RTM_NEWADDR {
                if let Some((index, info)) = parse_address(data) {
                    addresses.insert((index, info.address), info);
                }
            }
        },
    )?;
    Ok(addresses)
}

fn parse_address(data: &[u8]) -> Option<(u32, Ipv6AddressInfo)> {
    if *data.first()? != libc::AF_INET6 as u8 || *data.get(1)? > 128 {
        return None;
    }
    let index = u32_at(data, 4)?;
    let attrs = data.get(8..)?;
    // IFA_ADDRESS is the peer on point-to-point interfaces.
    let local =
        attribute(attrs, libc::IFA_LOCAL).or_else(|| attribute(attrs, libc::IFA_ADDRESS))?;
    let address = Ipv6Addr::from(<[u8; 16]>::try_from(local).ok()?);
    let flags = attribute(attrs, libc::IFA_FLAGS)
        .and_then(|flags| u32_at(flags, 0))
        .unwrap_or_else(|| u32::from(data[2]));
    let cache = attribute(attrs, libc::IFA_CACHEINFO);
    let preferred = cache.and_then(|cache| u32_at(cache, 0));
    let valid = cache.and_then(|cache| u32_at(cache, 4));
    let temporary = flags & libc::IFA_F_TEMPORARY != 0;
    let state = if flags & libc::IFA_F_DADFAILED != 0 {
        Ipv6AddressState::Duplicate
    } else if flags & (libc::IFA_F_TENTATIVE | libc::IFA_F_OPTIMISTIC) != 0 {
        Ipv6AddressState::Tentative
    } else if valid == Some(0) {
        Ipv6AddressState::Invalid
    } else if flags & libc::IFA_F_DEPRECATED != 0 || preferred == Some(0) {
        Ipv6AddressState::Deprecated
    } else {
        Ipv6AddressState::Preferred
    };
    let prefix_origin = match attribute(attrs, IFA_PROTO) {
        Some([1 | 3]) => Ipv6Origin::WellKnown, // IFAPROT_KERNEL_LO or IFAPROT_KERNEL_LL
        Some([2]) => Ipv6Origin::RouterAdvertisement, // IFAPROT_KERNEL_RA
        _ => Ipv6Origin::Unknown,
    };
    Some((
        index,
        Ipv6AddressInfo {
            address,
            prefix_length: Some(data[1]),
            state,
            prefix_origin,
            suffix_origin: if temporary {
                Ipv6Origin::Random
            } else {
                Ipv6Origin::Unknown
            },
            preferred_lifetime: preferred
                .map(Ipv6Lifetime::from_seconds)
                .unwrap_or_default(),
            valid_lifetime: valid.map(Ipv6Lifetime::from_seconds).unwrap_or_default(),
            temporary,
            scope: Ipv6Scope::of(address),
        },
    ))
}

pub(super) fn route_to(target: Ipv4Addr) -> io::Result<Option<(u32, Option<Ipv4Addr>)>> {
    let mut route = None;
    let mut request = [0_u8; 20];
    request[0] = libc::AF_INET as u8;
    request[1] = 32; // Full destination prefix in struct rtmsg.
    request[12..14].copy_from_slice(&8_u16.to_ne_bytes());
    request[14..16].copy_from_slice(&libc::RTA_DST.to_ne_bytes());
    request[16..20].copy_from_slice(&target.octets());
    query(
        libc::NETLINK_ROUTE,
        libc::RTM_GETROUTE,
        &request,
        false,
        |kind, data| {
            if kind == libc::RTM_NEWROUTE {
                route = parse_route(data);
            }
        },
    )?;
    Ok(route)
}

pub(super) fn virtual_links() -> io::Result<std::collections::BTreeSet<u32>> {
    let mut indexes = std::collections::BTreeSet::new();
    query(
        libc::NETLINK_ROUTE,
        libc::RTM_GETLINK,
        &[0_u8; 16],
        true,
        |kind, data| {
            if let Some(index) = (kind == libc::RTM_NEWLINK)
                .then(|| tunnel_link(data))
                .flatten()
            {
                indexes.insert(index);
            }
        },
    )?;
    Ok(indexes)
}

fn tunnel_link(data: &[u8]) -> Option<u32> {
    let attrs = data.get(16..)?;
    let link_info = attribute(attrs, libc::IFLA_LINKINFO)?;
    let kind = attribute(link_info, 1)?; // IFLA_INFO_KIND
    let kind = CStr::from_bytes_with_nul(kind).ok()?.to_str().ok()?;
    // Host bridges, bonds and VLANs can own the actual campus address.
    // Treat adapter kinds that represent a tunnel or local software link
    // as virtual without applying that rule to physical uplinks.
    matches!(
        kind,
        "tun"
            | "wireguard"
            | "veth"
            | "dummy"
            | "ip6tnl"
            | "sit"
            | "ipip"
            | "gre"
            | "gretap"
            | "ip6gre"
            | "ip6gretap"
            | "vti"
            | "vti6"
            | "erspan"
            | "vxlan"
            | "geneve"
            | "xfrm"
    )
    .then(|| u32_at(data, 4))
    .flatten()
}

pub(super) fn wifi_interfaces() -> io::Result<BTreeMap<u32, Option<String>>> {
    let mut family = None;
    let name = b"nl80211\0";
    let mut request = vec![CTRL_CMD_GETFAMILY, 2, 0, 0];
    request.extend_from_slice(&((name.len() + 4) as u16).to_ne_bytes());
    request.extend_from_slice(&CTRL_ATTR_FAMILY_NAME.to_ne_bytes());
    request.extend_from_slice(name);
    query(
        libc::NETLINK_GENERIC,
        GENL_ID_CTRL,
        &request,
        false,
        |kind, data| {
            if kind == GENL_ID_CTRL {
                family = data
                    .get(4..)
                    .and_then(|attrs| u16_at(attribute(attrs, CTRL_ATTR_FAMILY_ID)?, 0));
            }
        },
    )?;
    let Some(family) = family else {
        return Err(io::ErrorKind::NotFound.into());
    };
    let mut wifi = BTreeMap::new();
    query(
        libc::NETLINK_GENERIC,
        family,
        &[NL80211_CMD_GET_INTERFACE, 1, 0, 0],
        true,
        |kind, data| {
            if kind == family && data.first() == Some(&NL80211_CMD_NEW_INTERFACE) {
                if let Some((index, ssid)) = parse_wifi_interface(data) {
                    wifi.insert(index, ssid);
                }
            }
        },
    )?;
    Ok(wifi)
}

fn parse_wifi_interface(data: &[u8]) -> Option<(u32, Option<String>)> {
    let attrs = data.get(4..)?;
    let index = u32_at(attribute(attrs, NL80211_ATTR_IFINDEX)?, 0)?;
    let kind = u32_at(attribute(attrs, NL80211_ATTR_IFTYPE)?, 0)?;
    // The SSID of an AP interface describes our own AP, not an association.
    let ssid = (kind == NL80211_IFTYPE_STATION)
        .then(|| attribute(attrs, NL80211_ATTR_SSID))
        .flatten()
        .filter(|ssid| !ssid.is_empty() && ssid.len() <= 32)
        .and_then(|ssid| std::str::from_utf8(ssid).ok())
        .map(str::to_owned);
    Some((index, ssid))
}

fn parse_route(data: &[u8]) -> Option<(u32, Option<Ipv4Addr>)> {
    if *data.first()? != libc::AF_INET as u8 || *data.get(7)? != libc::RTN_UNICAST {
        return None;
    }
    let attrs = data.get(12..)?;
    let index = u32_at(attribute(attrs, libc::RTA_OIF)?, 0)?;
    let source = attribute(attrs, libc::RTA_PREFSRC)
        .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
        .map(Ipv4Addr::from);
    (index != 0).then_some((index, source))
}

fn query(
    protocol: libc::c_int,
    kind: u16,
    request: &[u8],
    dump: bool,
    mut record: impl FnMut(u16, &[u8]),
) -> io::Result<()> {
    let raw = unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC,
            protocol,
        )
    };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let socket = unsafe { OwnedFd::from_raw_fd(raw) };
    let timeout = libc::timeval {
        tv_sec: 0,
        tv_usec: 250_000,
    };
    if unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            (&raw const timeout).cast(),
            std::mem::size_of_val(&timeout) as libc::socklen_t,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut kernel: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    kernel.nl_family = libc::AF_NETLINK as libc::sa_family_t;
    let flags = libc::NLM_F_REQUEST | if dump { libc::NLM_F_DUMP } else { 0 };
    let mut message = Vec::with_capacity(HEADER_LEN + request.len());
    message.extend_from_slice(&((HEADER_LEN + request.len()) as u32).to_ne_bytes());
    message.extend_from_slice(&kind.to_ne_bytes());
    message.extend_from_slice(&(flags as u16).to_ne_bytes());
    message.extend_from_slice(&SEQUENCE.to_ne_bytes());
    message.extend_from_slice(&0_u32.to_ne_bytes());
    message.extend_from_slice(request);
    if unsafe {
        libc::sendto(
            socket.as_raw_fd(),
            message.as_ptr().cast(),
            message.len(),
            0,
            (&raw const kernel).cast(),
            std::mem::size_of_val(&kernel) as libc::socklen_t,
        )
    } != message.len() as isize
    {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0_u8; 64 * 1024];
    for _ in 0..64 {
        let mut sender = kernel;
        let mut sender_len = std::mem::size_of_val(&sender) as libc::socklen_t;
        let length = unsafe {
            libc::recvfrom(
                socket.as_raw_fd(),
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                libc::MSG_TRUNC,
                (&raw mut sender).cast(),
                &mut sender_len,
            )
        };
        if length < 0 {
            return Err(io::Error::last_os_error());
        }
        if sender_len as usize != std::mem::size_of_val(&sender) || sender.nl_pid != 0 {
            continue;
        }
        if length == 0 || length as usize > buffer.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut remaining = &buffer[..length as usize];
        while !remaining.is_empty() {
            let length = u32_at(remaining, 0).unwrap_or(0) as usize;
            if length < HEADER_LEN || length > remaining.len() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let frame = &remaining[..length];
            remaining = remaining
                .get(length.next_multiple_of(4)..)
                .unwrap_or_default();
            if u32_at(frame, 8) != Some(SEQUENCE) {
                continue;
            }
            if u16_at(frame, 6).unwrap_or(0) & libc::NLM_F_DUMP_INTR as u16 != 0 {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let kind = u16_at(frame, 4).unwrap_or(0);
            let data = &frame[HEADER_LEN..];
            match i32::from(kind) {
                libc::NLMSG_ERROR | libc::NLMSG_DONE => {
                    match u32_at(data, 0).map(|code| code as i32) {
                        Some(0) | None if i32::from(kind) == libc::NLMSG_DONE => return Ok(()),
                        Some(0) => continue,
                        Some(code) => {
                            return Err(io::Error::from_raw_os_error(code.saturating_neg()))
                        }
                        None => return Err(io::ErrorKind::InvalidData.into()),
                    }
                }
                libc::NLMSG_OVERRUN => return Err(io::ErrorKind::InvalidData.into()),
                _ => {
                    record(kind, data);
                    if !dump {
                        return Ok(());
                    }
                }
            }
        }
    }
    Err(io::ErrorKind::InvalidData.into())
}

fn attribute(mut data: &[u8], kind: u16) -> Option<&[u8]> {
    while !data.is_empty() {
        let length = usize::from(u16_at(data, 0)?);
        if length < 4 || length > data.len() {
            return None;
        }
        if u16_at(data, 2)? & 0x3fff == kind {
            return Some(&data[4..length]);
        }
        data = data.get(length.next_multiple_of(4)..)?;
    }
    None
}

fn u16_at(data: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_ne_bytes(
        data.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(
        data.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_local_address_flags_and_remaining_lifetimes() {
        let ip: Ipv6Addr = "2001:db8::1".parse().unwrap();
        let mut data = vec![libc::AF_INET6 as u8, 64, libc::IFA_F_DADFAILED as u8, 0];
        data.extend(12_u32.to_ne_bytes());
        let mut attr = |kind: u16, bytes: &[u8]| {
            data.extend(((4 + bytes.len()) as u16).to_ne_bytes());
            data.extend(kind.to_ne_bytes());
            data.extend(bytes);
            data.resize(data.len().next_multiple_of(4), 0);
        };
        attr(libc::IFA_ADDRESS, &Ipv6Addr::LOCALHOST.octets());
        attr(libc::IFA_LOCAL, &ip.octets());
        attr(libc::IFA_FLAGS, &libc::IFA_F_TEMPORARY.to_ne_bytes());
        let mut cache = [0; 16];
        cache[..4].copy_from_slice(&30_u32.to_ne_bytes());
        cache[4..8].copy_from_slice(&u32::MAX.to_ne_bytes());
        attr(libc::IFA_CACHEINFO, &cache);
        attr(IFA_PROTO, &[2]);
        let (index, address) = parse_address(&data).unwrap();
        assert_eq!(index, 12);
        assert_eq!(address.address, ip);
        assert_eq!(address.state, Ipv6AddressState::Preferred);
        assert!(address.temporary);
        assert_eq!(address.prefix_origin, Ipv6Origin::RouterAdvertisement);
        assert_eq!(address.preferred_lifetime, Ipv6Lifetime::Seconds(30));
        assert_eq!(address.valid_lifetime, Ipv6Lifetime::Infinite);
    }

    #[test]
    fn native_address_dump_and_route_query() {
        let addresses = ipv6_addresses().unwrap();
        if let Some(info) = addresses.values().find(|info| info.address.is_loopback()) {
            assert_eq!(info.state, Ipv6AddressState::Preferred);
        }
        assert_eq!(route_to(Ipv4Addr::LOCALHOST).unwrap(), None);
    }

    #[test]
    fn classifies_tunnel_links_without_excluding_host_bridges() {
        fn link(kind: &[u8]) -> Vec<u8> {
            let mut data = vec![0; 16];
            data[4..8].copy_from_slice(&7_u32.to_ne_bytes());
            let inner_size = kind.len() + 4;
            data.extend(((inner_size.next_multiple_of(4) + 4) as u16).to_ne_bytes());
            data.extend((libc::IFLA_LINKINFO | 0x8000).to_ne_bytes());
            data.extend((inner_size as u16).to_ne_bytes());
            data.extend(1_u16.to_ne_bytes());
            data.extend(kind);
            data.resize(data.len().next_multiple_of(4), 0);
            data
        }
        assert_eq!(tunnel_link(&link(b"wireguard\0")), Some(7));
        assert_eq!(tunnel_link(&link(b"bridge\0")), None);
        assert_eq!(tunnel_link(&link(b"vlan\0")), None);
    }
}
