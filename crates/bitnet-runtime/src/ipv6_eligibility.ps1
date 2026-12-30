# Pure checks shared by Windows diagnostics and the elevated maintenance helper.
function Test-GlobalIpv6($bytes) {
    # Match bitnet_core::is_public_ipv6, including documentation exclusions.
    return $bytes.Length -eq 16 -and ($bytes[0] -band 0xe0) -eq 0x20 -and
        !($bytes[0] -eq 0x20 -and $bytes[1] -eq 1 -and $bytes[2] -eq 0x0d -and $bytes[3] -eq 0xb8) -and
        !($bytes[0] -eq 0x3f -and $bytes[1] -eq 0xff -and $bytes[2] -lt 16)
}

function Test-Ipv6Adapter($adapter, [Nullable[bool]]$v4Bound, [Nullable[bool]]$v6Bound, $addresses, $routes) {
    if (!$adapter.ifIndex -or $adapter.Status -ne 'Up' -or $adapter.MediaConnectionState -ne 'Connected' -or
        $null -eq $v6Bound -or !($v4Bound -or $v6Bound)) { return $false }
    $physical = $adapter.HardwareInterface -and $adapter.InterfaceType -in @(6, 71)
    $management = $adapter.HardwareInterface -eq $false -and $adapter.InterfaceType -eq 6 -and
        $adapter.InterfaceDescription -like 'Hyper-V Virtual Ethernet Adapter*'
    if (!$physical -and !$management) { return $false }
    foreach ($route in $routes) {
        if ($route.InterfaceIndex -ne $adapter.ifIndex -or $route.Loopback -or
            (!$route.Immortal -and $route.ValidLifetime -le [TimeSpan]::Zero)) { continue }
        if (($v4Bound -and $route.DestinationPrefix -eq '0.0.0.0/0') -or
            ($v6Bound -and $route.DestinationPrefix -eq '::/0')) { return $true }
    }
    # Host-only switches can have a private subnet without providing an uplink.
    if (!$physical) { return $false }
    foreach ($row in $addresses) {
        if ($row.InterfaceIndex -ne $adapter.ifIndex -or $row.AddressState -notin @('Preferred','Deprecated') -or
            $row.ValidLifetime -le [TimeSpan]::Zero) { continue }
        $bytes = ([ipaddress]$row.IPAddress).GetAddressBytes()
        if ($v4Bound -and $bytes.Length -eq 4 -and $bytes[0] -ne 127 -and
            $row.IPAddress -notin @('0.0.0.0','255.255.255.255') -and ($bytes[0] -band 0xf0) -ne 0xe0 -and
            !($bytes[0] -eq 169 -and $bytes[1] -eq 254)) { return $true }
        if ($v6Bound -and $bytes.Length -eq 16 -and
            (($bytes[0] -band 0xfe) -eq 0xfc -or (Test-GlobalIpv6 $bytes))) { return $true }
    }
    return $false
}

# Re-evaluate the requested source under the adapter lock. A stale request
# must never switch silently between DHCP renewal and a disruptive rebind.
function Test-Ipv6Update($operation, $config, $addresses) {
    $dhcp = $false
    $slaac = $false
    $hasGlobal = $false
    foreach ($row in $addresses) {
        if ($row.InterfaceIndex -ne $config.InterfaceIndex -or $row.AddressFamily -ne 'IPv6') { continue }
        $bytes = ([ipaddress]$row.IPAddress).GetAddressBytes()
        if (!(Test-GlobalIpv6 $bytes)) { continue }
        # Only a valid Preferred/Deprecated global address counts as present.
        if ($row.AddressState -notin @('Preferred','Deprecated') -or $row.ValidLifetime -le [TimeSpan]::Zero) { continue }
        $hasGlobal = $true
        if ($row.PrefixOrigin -eq 'Dhcp' -or $row.SuffixOrigin -eq 'Dhcp') {
            $dhcp = $true
        } elseif ($row.PrefixOrigin -eq 'RouterAdvertisement') {
            $slaac = $true
        }
    }
    if (!$hasGlobal) {
        $dhcp = $config.Dhcp -eq 'Enabled' -and $config.ManagedAddressConfiguration -eq 'Enabled'
        $slaac = !$dhcp
    }
    if ($operation -eq 'ipv6-renew-dhcp') { return $dhcp -and $config.Dhcp -eq 'Enabled' }
    if ($operation -eq 'ipv6-refresh-slaac') { return $slaac -and $config.RouterDiscovery -eq 'Enabled' }
    return $false
}
