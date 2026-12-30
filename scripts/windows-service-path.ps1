# Shared by the read-only VM observer and the disposable CI installer.
function Get-BitNetServiceEngine([ValidateSet('x64','x86','arm64')] [string]$Arch) {
    $base = if ($Arch -eq 'x86') { ${env:ProgramFiles(x86)} } else { $env:ProgramFiles }
    if (-not $base -or -not [IO.Path]::IsPathFullyQualified($base)) { throw 'Missing Program Files root' }
    Join-Path $base 'BitNet Service\bitnet-engine.exe'
}

function Test-BitNetServiceCommand([string]$Engine, $RegistryValue, $ScmValue) {
    # Never split an unquoted path on spaces or normalize malformed quotes.
    $expected = '"' + $Engine + '" --service'
    foreach ($value in $RegistryValue, $ScmValue) {
        if ($value -isnot [string] -or
            -not $value.Equals($expected, [StringComparison]::OrdinalIgnoreCase) -or
            -not $value.EndsWith('" --service', [StringComparison]::Ordinal)) { return $false }
    }
    return $true
}

function Get-BitNetServiceState([string]$Engine) {
    # Win32_Service.PathName maps to QUERY_SERVICE_CONFIG.lpBinaryPathName.
    $svc = Get-CimInstance Win32_Service -Filter "Name='BitNet'" -Property Name,State,StartMode,ProcessId,PathName -ErrorAction Stop
    if (-not $svc) { return @{ state = 'Absent'; start = 'Absent'; pid = 0; imageValid = $false } }
    $start = $svc.StartMode
    $key = Get-Item -LiteralPath 'HKLM:\SYSTEM\CurrentControlSet\Services\BitNet' -ErrorAction Stop
    try {
        if ($start -eq 'Auto' -and $key.GetValue('DelayedAutoStart',0) -eq 1) { $start = 'DelayedAuto' }
        $raw = $key.GetValue('ImagePath', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    } finally { $key.Dispose() }
    # Snapshots exclude command lines, even for malformed values.
    @{ state = $svc.State; start = $start; pid = $svc.ProcessId
       imageValid = Test-BitNetServiceCommand $Engine $raw $svc.PathName }
}
