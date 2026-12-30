//! Native interface snapshots and conservative route selection.
use bitnet_core::{AppError, NetworkBinding, NetworkInterface};
use std::net::Ipv4Addr;
use tokio::sync::watch;

#[cfg(windows)]
#[path = "network_windows.rs"]
mod native;
#[cfg(unix)]
#[path = "network_unix.rs"]
mod native;

#[cfg(windows)]
pub(crate) use native::has_dns_servers;

pub fn interfaces() -> Result<Vec<NetworkInterface>, AppError> {
    native::interfaces()
}

/// Policy reads may start PowerShell. Keep them off the engine runtime and
/// out of ordinary route selection. Maintenance always requires a fresh read.
pub async fn interfaces_with_policy(force: bool) -> Result<Vec<NetworkInterface>, AppError> {
    tokio::task::spawn_blocking(move || {
        #[cfg(windows)]
        native::refresh_ipv6_policy(force);
        #[cfg(not(windows))]
        let _ = force;
        interfaces()
    })
    .await
    .map_err(|_| {
        AppError::new(
            bitnet_core::ErrorCode::Unavailable,
            "Could not read network interfaces",
        )
    })?
}

pub fn preferred_binding(target: Ipv4Addr) -> Result<Option<NetworkBinding>, AppError> {
    native::preferred_binding(target)
}

/// Keep this guard alive for native notifications. Snapshot polling remains necessary as a fallback.
pub struct NetworkChanges {
    pub receiver: watch::Receiver<u64>,
    pub polling_only: bool,
    _native: Option<native::ChangeGuard>,
    _keepalive: watch::Sender<u64>,
}
pub fn subscribe_changes() -> Result<NetworkChanges, AppError> {
    let (sender, receiver) = watch::channel(0);
    let keepalive = sender.clone();
    Ok(complete_subscription(
        receiver,
        keepalive,
        native::subscribe(sender),
    ))
}
fn complete_subscription(
    receiver: watch::Receiver<u64>,
    keepalive: watch::Sender<u64>,
    result: Result<native::ChangeGuard, AppError>,
) -> NetworkChanges {
    let guard = result.ok();
    let polling_only = guard.as_ref().is_none_or(native::polling_only);
    NetworkChanges {
        receiver,
        polling_only,
        _native: guard,
        _keepalive: keepalive,
    }
}
pub(crate) fn is_tunnel(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [
        "wireguard",
        "wintun",
        "tailscale",
        "zerotier",
        "mihomo",
        "clash",
        "openvpn",
        "tunnel",
        "loopback",
    ]
    .iter()
    .any(|s| n.contains(s))
        || n.starts_with("tun")
        || n.starts_with("tap")
        || n.starts_with("utun")
        || n.starts_with("wg")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loopback_is_not_an_authentication_binding() {
        assert!(preferred_binding(Ipv4Addr::LOCALHOST).unwrap().is_none());
    }
    #[test]
    fn native_notification_registration_can_be_released() {
        #[cfg(any(windows, target_os = "linux"))]
        {
            let guard = subscribe_changes().unwrap();
            let _ = guard.receiver.borrow().to_owned();
            drop(guard);
        }
    }
    #[test]
    fn denied_native_notifications_keep_polling_channel_open() {
        let (sender, receiver) = watch::channel(0);
        let guard = complete_subscription(
            receiver,
            sender,
            Err(AppError::new(
                bitnet_core::ErrorCode::PermissionDenied,
                "fixture",
            )),
        );
        assert!(guard.polling_only);
        assert!(matches!(guard.receiver.has_changed(), Ok(false)));
    }
}
