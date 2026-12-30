#requires -Version 7.2
# Real MSI transactions on a fresh GitHub-hosted Windows worker only.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('x86','x64','arm64')][string]$Arch,
    [Parameter(Mandatory)][string]$Directory
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/windows-service-path.ps1"
if (-not $IsWindows -or -not [Environment]::Is64BitProcess -or
    $env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'Service MSI checks require a disposable GitHub-hosted Windows runner'
}
$family = '{7FBA8135-7341-4F91-A39E-615190032EA2}'
$engine = Get-BitNetServiceEngine $Arch
$installer = New-Object -ComObject WindowsInstaller.Installer
$baseline = (Get-Item -LiteralPath "$PSScriptRoot/../target/service-test-$Arch/baseline.msi").FullName
$packages = @(Get-ChildItem -LiteralPath $Directory -File -Filter "BitNet-*-windows-$Arch-Service.msi")
if ($packages.Count -ne 1) { throw 'Expected one target service MSI' }
$target = $packages[0].FullName

function Get-MsiValue($Database, [string]$Query) {
    $view = $Database.OpenView($Query)
    try {
        [void]$view.Execute()
        $row = $view.Fetch()
        if (-not $row) { throw 'Missing MSI registration metadata' }
        return [string]$row.StringData(1)
    } finally { $view.Close() }
}

function Get-ServicePackage([string]$Path) {
    $db = $installer.OpenDatabase($Path, 0)
    $upgrade = Get-MsiValue $db 'SELECT `Value` FROM `Property` WHERE `Property` = ''UpgradeCode'''
    $start = Get-MsiValue $db 'SELECT `Condition` FROM `InstallExecuteSequence` WHERE `Action` = ''StartServices'''
    $secure = Get-MsiValue $db 'SELECT `Value` FROM `Property` WHERE `Property` = ''SecureCustomProperties'''
    if ($upgrade -ne $family -or $start -cne 'NOT (BITNET_SETUP_DEFER_START = "1")' -or
        $secure.Split(';') -cnotcontains 'BITNET_SETUP_DEFER_START') {
        throw 'Service package identity or deferred-start contract mismatch'
    }
    @{
        path = $Path
        code = Get-MsiValue $db 'SELECT `Value` FROM `Property` WHERE `Property` = ''ProductCode'''
        version = [version](Get-MsiValue $db 'SELECT `Value` FROM `Property` WHERE `Property` = ''ProductVersion''')
        component = Get-MsiValue $db 'SELECT `ComponentId` FROM `Component` WHERE `Component` = ''SystemEngine'''
    }
}

function Invoke-ServiceMsi($Package, [string]$Phase) {
    $arguments = @('/qn','/norestart','BITNET_SETUP_DEFER_START=1')
    if ($Phase -eq 'remove') {
        $arguments += '/x', $Package.code
    } else {
        $arguments += '/i', ('"' + $Package.path + '"')
        if ($Phase -eq 'repair') { $arguments += 'REINSTALL=ALL','REINSTALLMODE=vamus' }
    }
    $process = Start-Process -FilePath "$env:SystemRoot\System32\msiexec.exe" -ArgumentList $arguments -WindowStyle Hidden -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "$Phase MSI failed with code $($process.ExitCode)" }
    $installed = @($installer.RelatedProducts($family))
    $state = Get-BitNetServiceState $engine
    if ($Phase -eq 'remove') {
        if ($installed.Count -or $state.state -ne 'Absent') { throw 'Service registration left after removal' }
        return
    }
    if ($installed.Count -ne 1 -or $installed[0] -ne $Package.code -or
        $installer.ComponentPath($Package.code, $Package.component) -ne $engine -or
        -not (Test-Path -LiteralPath $engine -PathType Leaf)) { throw "$Phase service component mismatch" }
    if ($state.state -ne 'Stopped' -or -not $state.imageValid) { throw "$Phase service state or ImagePath mismatch" }
    Write-Output "$Arch $Phase passed: service stopped, quoted engine and --service verified"
}

$old = Get-ServicePackage $baseline
$new = Get-ServicePackage $target
if ($old.code -eq $new.code -or $old.version -ge $new.version) { throw 'Invalid upgrade baseline' }
if (@($installer.RelatedProducts($family)).Count -or (Get-BitNetServiceState $engine).state -ne 'Absent' -or
    (Test-Path 'HKLM:\SYSTEM\CurrentControlSet\Services\BitNet') -or
    (Test-Path -LiteralPath (Split-Path $engine)) -or (Test-Path -LiteralPath "$env:ProgramData\BitNet")) {
    throw 'An existing BitNet installation or data directory is present'
}
try {
    Invoke-ServiceMsi $new install
    Invoke-ServiceMsi $new repair
    Invoke-ServiceMsi $new remove
    Invoke-ServiceMsi $old baseline
    Invoke-ServiceMsi $new upgrade
} finally {
    foreach ($package in $new, $old) {
        if ($package.code -in @($installer.RelatedProducts($family))) { Invoke-ServiceMsi $package remove }
    }
}
