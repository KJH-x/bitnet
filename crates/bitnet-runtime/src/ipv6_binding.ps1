# The host supplies a validated adapter GUID, index, and closed action name.
$ErrorActionPreference = 'Stop'
$env:PSModulePath = [IO.Path]::Combine($PSHOME, 'Modules')
$bindingId = '{{{0}}}::ms_tcpip6' -f $interfaceGuid

function Get-TargetBinding {
    $bindings = @(Get-NetAdapterBinding -ComponentID ms_tcpip6 -IncludeHidden -AllBindings |
        Where-Object { $_.InstanceID -ieq $bindingId })
    if ($bindings.Count -ne 1) {
        throw 'IPv6 binding not found'
    }
    return $bindings[0]
}

function Set-TargetBinding([bool]$enabled) {
    $binding = Get-TargetBinding
    if ($binding.Enabled -ne $enabled) {
        Set-NetAdapterBinding -InputObject $binding -Enabled $enabled -Confirm:$false
    }
    for ($attempt = 0; $attempt -lt 8; $attempt++) {
        if ((Get-TargetBinding).Enabled -eq $enabled) {
            return
        }
        Start-Sleep -Milliseconds 250
    }
    throw 'IPv6 binding did not reach the requested state'
}

function Get-TargetAdapter {
    $matches = @(Get-NetAdapter -IncludeHidden | Where-Object {
        $_.ifIndex -eq $interfaceIndex -and ([string]$_.InterfaceGuid).Trim('{}') -ieq $interfaceGuid
    })
    if ($matches.Count -ne 1) {
        exit 2
    }
    return $matches[0]
}

function Get-QualifiedAdapter {
    $v4Id = '{{{0}}}::ms_tcpip' -f $interfaceGuid
    $bindings = @(Get-NetAdapterBinding -IncludeHidden -AllBindings | Where-Object {
        $_.InstanceID -in @($v4Id, $bindingId)
    })
    $ipv4 = @($bindings | Where-Object { $_.InstanceID -eq $v4Id -and $_.Enabled }).Count -eq 1
    $ipv6 = @($bindings | Where-Object InstanceID -eq $bindingId)
    if ($ipv6.Count -ne 1 -or $ipv6[0].Enabled -ne ($action -ne 'ipv6-enable')) { exit 2 }
    $addresses = @(Get-NetIPAddress -PolicyStore ActiveStore | Where-Object InterfaceIndex -eq $interfaceIndex)
    $routes = @(Get-NetRoute -PolicyStore ActiveStore | Where-Object InterfaceIndex -eq $interfaceIndex)
    if ($action -in @('ipv6-renew-dhcp', 'ipv6-refresh-slaac')) {
        $config = @(Get-NetIPInterface -AddressFamily IPv6 | Where-Object InterfaceIndex -eq $interfaceIndex)
        if ($config.Count -ne 1 -or !(Test-Ipv6Update $action $config[0] $addresses)) { exit 2 }
    }
    $adapter = Get-TargetAdapter
    if (!(Test-Ipv6Adapter $adapter $ipv4 $ipv6[0].Enabled $addresses $routes)) { exit 2 }
    return $adapter
}

function Get-LiteralAlias($adapter) {
    # ipconfig accepts patterns; only pass a single literal adapter alias.
    $alias = [string]$adapter.Name
    if ([string]::IsNullOrWhiteSpace($alias) -or $alias -match '[*?"/]|[\x00-\x1f]|^[- ]|[\\ ]$') {
        exit 2
    }
    return $alias
}

function Invoke-Renew([string]$alias) {
    if ((Get-TargetAdapter).Name -cne $alias) { exit 2 }
    & ([IO.Path]::Combine($PSHOME, '..', '..', 'ipconfig.exe')) /renew6 $alias | Out-Null
    if ($LASTEXITCODE -ne 0) { exit 1 }
}

try {
    Import-Module -Name ([IO.Path]::Combine($PSHOME, 'Modules', 'NetAdapter', 'NetAdapter.psd1'))
    $mutex = [Threading.Mutex]::new($false, "Global\BitNet.IPv6.$interfaceGuid")
    $owned = $false
    try {
        try {
            $owned = $mutex.WaitOne(0)
        } catch [Threading.AbandonedMutexException] {
            $owned = $true
        }
        if (!$owned) {
            exit 3
        }
        $adapter = Get-QualifiedAdapter
        switch ($action) {
            'ipv6-enable'  { Set-TargetBinding $true }
            'ipv6-disable' { Set-TargetBinding $false }
            { $_ -eq 'ipv6-reset' -or $_ -eq 'ipv6-refresh-slaac' } {
                try {
                    Set-TargetBinding $false
                } finally {
                    Set-TargetBinding $true
                }
            }
            'ipv6-renew-dhcp' {
                Invoke-Renew (Get-LiteralAlias $adapter)
            }
            'ipv6-restart-adapter' {
                try {
                    Restart-NetAdapter -InputObject $adapter -Confirm:$false
                } finally {
                    $current = Get-TargetAdapter
                    if ($current.Status -eq 'Disabled') {
                        Enable-NetAdapter -InputObject $current -Confirm:$false
                    }
                }
                if ((Get-TargetAdapter).Status -eq 'Disabled') { exit 1 }
            }
            default { exit 1 }
        }
    } finally {
        if ($owned) {
            $mutex.ReleaseMutex()
        }
        $mutex.Dispose()
    }
} catch {
    exit 1
}
exit 0
