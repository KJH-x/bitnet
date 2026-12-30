#requires -Version 7.2
<#
.SYNOPSIS
Read-only Windows Setup acceptance checks for a disposable, offline x64 VM.
.DESCRIPTION
Use a clean snapshot and a local Windows account with no campus credentials.
Run the observer in an elevated PowerShell under that SAME account. Start the
wizard manually in the desktop under test. No installs, service control, real
authentication, credential/configuration reads, or raw log exports occur here.
Output goes to .local/setup-vm/<Case> in this checkout. Use a new Case each time.

1. Take a before snapshot. State the intended UI path with -Wizard normal or
   admin. This label is supplied by the operator. Use normal Explorer double
   click for normal, Run as administrator for admin. Repeat user and service
   installs from clean snapshots with and without the checkbox (-Launch none).
   For service mode the default expected state is Running / Auto. Override
   -ExpectedService and -ExpectedStart for independent checkbox combinations.
2. In a second observer terminal start watch. Perform the chosen operation
   manually. Keep the window open after Finish. For upgrade or repair keep a
   known baseline visible or tray-only. For uninstall remove both components
   in service mode. For rollback use a disposable lab failure fixture after
   the first MSI commits. For busy cancel at the 1618 preflight. Use the
   signed published installer and verify hashes independently before testing.
3. Run after once the desktop and service settle. Pass the observed Setup
   exit code when available (required for busy). Uninstall from Settings may
   have no Setup exit code. Watch stops on after or at its time limit.
   Inspect watch.jsonl for wall-clock transitions and cumulative CPU per PID,
   and after.json for service timings and MSI results. Sample intervals are
   approximate. System process counters include unrelated OS work.
.EXAMPLE
./scripts/test-windows-setup-vm.ps1 -Case clean-admin -Phase before -Mode service -Scenario install -Wizard admin
./scripts/test-windows-setup-vm.ps1 -Case clean-admin -Phase watch -DurationSeconds 180
./scripts/test-windows-setup-vm.ps1 -Case clean-admin -Phase after -SetupExitCode 0
.EXAMPLE
./scripts/test-windows-setup-vm.ps1 -Phase selftest
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('before','watch','after','selftest')][string]$Phase,
    [ValidatePattern('^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$')][string]$Case,
    [ValidateSet('user','service')][string]$Mode,
    [ValidateSet('install','upgrade','repair','uninstall','rollback','busy')][string]$Scenario,
    [ValidateSet('normal','admin','settings')][string]$Wizard = 'normal',
    [ValidateSet('visible','tray','none','preserve')][string]$Launch,
    [ValidateSet('Running','Stopped','preserve')][string]$ExpectedService,
    [ValidateSet('Auto','DelayedAuto','Manual','Disabled','preserve')][string]$ExpectedStart,
    [ValidatePattern('^\d+\.\d+\.\d+$')][string]$ExpectedVersion = '0.3.7',
    [ValidateRange(1,3600)][int]$DurationSeconds = 180,
    [int]$SetupExitCode = -1
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/windows-service-path.ps1"

function Save-Observation($Path, $Value) {
    $bytes = [Text.Encoding]::UTF8.GetBytes(($Value | ConvertTo-Json -Depth 9))
    $out = [IO.File]::Open($Path, 'CreateNew', 'Write', 'None')
    try { $out.Write($bytes) } finally { $out.Dispose() }
}

function Get-Products {
    # Windows Installer automation reads the three product families without
    # triggering WMI Win32_Product consistency checks.
    $msi = New-Object -ComObject WindowsInstaller.Installer
    $families = [ordered]@{
        user    = '{81E2553E-095D-49AF-A95A-B0FD47A3E61E}'
        machine = '{A15D7695-F2DE-4C62-B2C7-C7791F7A94EB}'
        service = '{7FBA8135-7341-4F91-A39E-615190032EA2}'
    }
    foreach ($key in $families.Keys) {
        foreach ($product in $msi.RelatedProducts($families[$key])) {
            $version = $msi.ProductInfo($product, 'VersionString')
            if ($version -notmatch '^\d+\.\d+\.\d+$') { throw "Invalid $key product version" }
            "$key/$version"
        }
    }
}

function Get-DesktopClients($Directory) {
    if (-not ('BitNetWindowProbe' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class BitNetWindowProbe {
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("advapi32.dll")] static extern bool OpenProcessToken(IntPtr p, uint access, out IntPtr t);
    [DllImport("advapi32.dll")] static extern bool GetTokenInformation(IntPtr t, int kind, out int v, int length, out int size);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
    public static bool? Elevated(IntPtr process) {
        if (!OpenProcessToken(process, 8, out var t)) return null;
        try { if (GetTokenInformation(t, 20, out var v, 4, out _)) return v != 0; return null; }
        finally { CloseHandle(t); }
    }
}
'@
    }
    $session = [Diagnostics.Process]::GetCurrentProcess().SessionId
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $filter = "SessionId = $session AND (Name='bitnet-gui.exe' OR Name='bitnet-tray.exe')"
    foreach ($row in (Get-CimInstance Win32_Process -Filter $filter -Property Name,ProcessId,ParentProcessId,ExecutablePath,Handle)) {
        $proc = [Diagnostics.Process]::GetProcessById($row.ProcessId)
        try {
            [pscustomobject]@{
                image = $row.Name
                pid = $row.ProcessId
                parent = $row.ParentProcessId
                installed = $row.ExecutablePath -eq (Join-Path $Directory $row.Name)
                owner = (Invoke-CimMethod -InputObject $row -MethodName GetOwnerSid).Sid -eq $sid
                elevated = [BitNetWindowProbe]::Elevated($proc.Handle)
                visible = [BitNetWindowProbe]::IsWindowVisible($proc.MainWindowHandle)
            }
        } finally { $proc.Dispose() }
    }
}

function Get-SetupSnapshot($Deployment) {
    $engine = Get-BitNetServiceEngine x64
    $dir = if ($Deployment -eq 'service') { "$env:ProgramFiles\BitNet" } else { "$env:LOCALAPPDATA\Programs\BitNet" }
    $files = foreach ($file in 'bitnet-maint.exe','bitnet-tray.exe','bitnet-gui.exe','bitnet-engine.exe','service') {
        $path = if ($file -eq 'service') { $engine } else { Join-Path $dir $file }
        if (Test-Path -LiteralPath $path -PathType Leaf) {
            "$file/$((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash)"
        }
    }
    [pscustomobject]@{
        at = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        products = @(Get-Products)
        images = @($files)
        service = Get-BitNetServiceState $engine
        desktop = @(Get-DesktopClients $dir)
    }
}

function Watch-Setup($OutputDir) {
    $stream = [IO.File]::Open((Join-Path $OutputDir 'watch.jsonl'),'CreateNew','Write','Read')
    $writer = [IO.StreamWriter]::new($stream)
    $names = 'bitnet-engine','bitnet-maint','msiexec','SrTasks','SearchIndexer','consent'
    $clock = [Diagnostics.Stopwatch]::StartNew()
    try {
        while ($clock.Elapsed.TotalSeconds -lt $DurationSeconds -and -not (Test-Path "$OutputDir\after.json")) {
            $cpu = foreach ($proc in (Get-Process -Name $names -ErrorAction SilentlyContinue)) {
                try {
                    $time = $proc.TotalProcessorTime
                    $ms = if ($time) { [math]::Round($time.TotalMilliseconds) }
                    @{ image = $proc.ProcessName; pid = $proc.Id; cpu_ms = $ms }
                } catch [InvalidOperationException] {
                    # Exited between enumeration and sampling.
                } finally { $proc.Dispose() }
            }
            $state = (Get-Service -Name BitNet -ErrorAction SilentlyContinue).Status
            $writer.WriteLine((@{
                elapsed_ms = $clock.ElapsedMilliseconds; at = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
                service = $(if ($null -ne $state) { $state.ToString() } else { 'Absent' })
                processes = @($cpu)
            } | ConvertTo-Json -Depth 5 -Compress))
            $writer.Flush()
            Start-Sleep -Milliseconds 250
        }
    } finally { $writer.Dispose() }
}

function Get-SetupEvidence([long]$Since) {
    # Export only fixed labels, numeric counters and results. No log lines,
    # command lines, account names, SIDs, paths or settings enter the report.
    foreach ($folder in "$env:ProgramData\BitNetMaintenance\logs","$env:LOCALAPPDATA\BitNet\maintenance\logs") {
        if (-not (Test-Path -LiteralPath $folder)) { continue }
        foreach ($file in (Get-ChildItem -LiteralPath $folder -File)) {
            if ($file.Name -match '^(\d+)-\d+-\d+-(Client|ClientMachine|Service)\.msi-(install|repair|rollback|shortcut|uninstall)\.log$') {
                $at = [long]$Matches[1]
                if ($at -lt $Since) { continue }
                $item = @{ kind = 'msi'; at = $at; package = $Matches[2]; action = $Matches[3]; code = $null }
                foreach ($line in (Get-Content -LiteralPath $file.FullName -Tail 120)) {
                    if ($line -match 'MainEngineThread is returning (\d+)') { $item.code = [int]$Matches[1] }
                }
                $item
            } elseif ($file.Name -match '^recovery-(\d+)-\d+\.json$' -and [long]$Matches[1] -ge $Since) {
                $at = [long]$Matches[1]
                $report = Get-Content -Raw -LiteralPath $file.FullName | ConvertFrom-Json
                @{ kind = 'recovery'; at = $at; recovered = ($report.recovered -eq $true)
                   failedSteps = @($report.steps | Where-Object { -not $_.ok }).Count }
            }
        }
    }
    $log = "$env:ProgramData\BitNet\logs\engine.jsonl"
    if (Test-Path -LiteralPath $log) {
        foreach ($line in (Get-Content -LiteralPath $log -Tail 400)) {
            if (-not $line.Contains('service_timing')) { continue }
            try { $event = $line | ConvertFrom-Json } catch { continue }
            $d = $event.details
            if ($event.kind -ne 'service_timing' -or $event.at_ms -lt $Since -or $d.stage -notmatch '^[a-z_]{1,48}$') { continue }
            $item = @{ kind = 'service'; at = [long]$event.at_ms; stage = $d.stage }
            foreach ($key in 'pid','tid','thread_cpu_us','since_stop_ms','stop_report_ms') {
                if ($null -ne $d.$key) { $item[$key] = [long]$d.$key }
            }
            $item
        }
    }
}

function Test-SetupResult($Plan, $Before, $After, $Evidence, [int]$ExitCode) {
    $undo = $Plan.scenario -in 'rollback','busy'
    $remove = $Plan.scenario -eq 'uninstall'
    $version = $Plan.version
    if ($ExitCode -ne -1 -and (($ExitCode -eq 0) -eq $undo)) { 'Unexpected installer exit code' }
    if ($Plan.scenario -eq 'busy' -and $ExitCode -ne 1618) { 'Expected Setup cancellation with 1618' }
    $personal = $Plan.mode -eq 'user'
    $other = @($Before.products | Where-Object { $personal -and $_ -like 'service/*' })
    $otherImages = @($Before.images | Where-Object { $personal -and $_ -like 'service/*' })
    if ($personal -and (($otherImages -join ',') -ne (@($After.images | Where-Object { $_ -like 'service/*' }) -join ','))) {
        'Separate service binary changed'
    }
    if ($Plan.scenario -ne 'install' -and $Before.products.Count -le $other.Count) { 'Missing installed baseline' }
    if ($Plan.scenario -eq 'install' -and $Before.products.Count -ne $other.Count) { 'Expected a clean snapshot' }
    if ($undo) {
        if (($Before.products -join ',') -ne ($After.products -join ',')) { 'Product versions changed' }
        if (($Before.images -join ',') -ne ($After.images -join ',')) { 'Installed binaries changed' }
    } elseif ($remove) {
        if (($After.products -join ',') -ne ($other -join ',') -or $After.images.Count -ne $otherImages.Count) {
            'Removed components or retained service differ from plan'
        }
    } else {
        $expected = if ($Plan.mode -eq 'service') { "machine/$version,service/$version" } else { (@("user/$version") + $other) -join ',' }
        if (($After.products -join ',') -ne $expected) { 'MSI version or scope mismatch' }
        if (-not $personal -and $After.service.imageValid -ne $true) { 'Service ImagePath mismatch' }
        if ($After.images.Count -ne (4 + [int]($Plan.mode -eq 'service') + $otherImages.Count)) { 'Missing or unexpected executable' }
        if ($Plan.scenario -eq 'upgrade' -and ($Before.products -join ',') -eq $expected) { 'Upgrade baseline already at target' }
        if ($Plan.scenario -eq 'repair' -and ($Before.products -join ',') -ne $expected) { 'Repair baseline has another version' }
    }
    if ($Plan.scenario -eq 'rollback' -and -not @($Evidence | Where-Object { $_.kind -eq 'recovery' -and $_.recovered }).Count) { 'No completed recovery record' }
    if (@($Evidence | Where-Object { $_.kind -eq 'recovery' -and (-not $_.recovered -or $_.failedSteps) }).Count) { 'Incomplete recovery' }
    $state = $Plan.service
    $start = $Plan.start
    if ($state -eq 'preserve') { $state = $Before.service.state }
    if ($start -eq 'preserve') { $start = $Before.service.start }
    if ($After.service.state -ne $state -or $After.service.start -ne $start) { 'Service state or startup type mismatch' }
    if ($state -eq 'Running' -and -not $After.service.pid) { 'Running service has no PID' }
    $wanted = $Plan.launch
    if ($wanted -eq 'preserve') {
        $wanted = if (@($Before.desktop | Where-Object { $_.image -eq 'bitnet-gui.exe' -and $_.visible }).Count) { 'visible' }
                  elseif ($Before.desktop.Count) { 'tray' } else { 'none' }
    }
    $gui = @($After.desktop | Where-Object image -eq 'bitnet-gui.exe')
    $tray = @($After.desktop | Where-Object image -eq 'bitnet-tray.exe')
    if ($tray.Count -ne [int]($wanted -ne 'none') -or $gui.Count -ne [int]($wanted -eq 'visible')) { 'Unexpected tray or GUI count' }
    if ($wanted -eq 'visible' -and (-not $gui[0].visible -or $gui[0].parent -ne $tray[0].pid)) { 'Window hidden or wrong parent' }
    foreach ($app in $After.desktop) {
        if (-not $app.installed -or -not $app.owner -or $app.elevated -ne $false) { 'Wrong client location, user or elevation' }
    }
}

function Test-ObservationRules {
    $engine = 'D:\Program Files (x86)\BitNet Service\bitnet-engine.exe'
    $good = '"' + $engine + '" --service'
    if (-not (Test-BitNetServiceCommand $engine $good $good)) { throw 'Valid ImagePath rejected' }
    foreach ($bad in @($null, '', 123, "$engine --service", ('"' + $engine + ' --service"'),
                       $good.Substring(1), $good.Replace('" --', ' --'), "$good --extra",
                       $good.Replace('(x86)', '(x64)'), $good.Replace('bitnet-engine','bitnet-cli'),
                       $good.Replace('--service','--SERVICE'), $good.Replace('D:\Program Files (x86)','%ProgramFiles(x86)%'))) {
        if ((Test-BitNetServiceCommand $engine $bad $good) -or
            (Test-BitNetServiceCommand $engine $good $bad) -or
            (Test-BitNetServiceCommand $engine $bad $bad)) { throw 'Invalid service command accepted' }
    }
    $empty = @{ products = @(); images = @(); desktop = @(); service = @{ state = 'Absent'; start = 'Absent' } }
    $plan = @{ scenario = 'install'; mode = 'service'; version = '0.3.4'; service = 'Running'; start = 'Auto'; launch = 'visible' }
    $tray = @{ image = 'bitnet-tray.exe'; pid = 10; owner = $true; installed = $true; elevated = $false }
    $gui = @{ image = 'bitnet-gui.exe'; parent = 10; visible = $true; owner = $true; installed = $true; elevated = $false }
    $ok = @{ products = @('machine/0.3.4','service/0.3.4'); images = @(1..5); desktop = @($tray,$gui)
             service = @{ state = 'Running'; start = 'Auto'; pid = 20; imageValid = $true } }
    if (Test-SetupResult $plan $empty $ok @() 0) { throw 'Clean install failed' }
    foreach ($scenario in 'install','upgrade','repair') {
        $casePlan = $plan.Clone()
        $casePlan.scenario = $scenario
        $baseline = $ok.Clone()
        if ($scenario -eq 'install') { $baseline = $empty }
        if ($scenario -eq 'upgrade') { $baseline.products = @('machine/0.3.3','service/0.3.3') }
        if (Test-SetupResult $casePlan $baseline $ok @() 0) { throw "Rejected $scenario" }
        $invalid = $ok.Clone()
        $invalid.service = $ok.service.Clone()
        $invalid.service.imageValid = $false
        $errors = @(Test-SetupResult $casePlan $baseline $invalid @() 0)
        if (($errors -join ',') -ne 'Service ImagePath mismatch') { throw "Missed $scenario ImagePath" }
    }
    foreach ($bad in @(@(),@($tray),@($tray,$tray,$gui))) {
        $mismatch = $ok.Clone()
        $mismatch.desktop = $bad
        if (-not (Test-SetupResult $plan $empty $mismatch @() 0)) { throw 'Desktop count missed' }
    }
    $gui.elevated = $true
    if (-not (Test-SetupResult $plan $empty $ok @() 0)) { throw 'Elevated GUI missed' }
    $gui.elevated = $false
    $plan.scenario = 'rollback'
    $plan.launch = $plan.service = $plan.start = 'preserve'
    if (Test-SetupResult $plan $ok $ok @(@{ kind = 'recovery'; recovered = $true }) 1) { throw 'Rollback failed' }
    if (-not (Test-SetupResult $plan $ok $ok @() 1)) { throw 'Missing journal accepted' }
    $plan.scenario = 'busy'
    if (Test-SetupResult $plan $ok $ok @() 1618) { throw 'Preflight failed' }
    if (-not (Test-SetupResult $plan $ok $empty @() 1618)) { throw 'Destructive preflight accepted' }
    $separate = @{ products = @('service/0.3.3'); images = @('service/old'); desktop = @(); service = $ok.service }
    $personal = @{ products = @('user/0.3.4','service/0.3.3'); images = @(1,2,3,4,'service/old')
                   desktop = @(); service = $ok.service }
    $plan.mode = 'user'
    $plan.scenario = 'install'
    if (Test-SetupResult $plan $separate $personal @() 0) { throw 'Separate service install rejected' }
    $plan.scenario = 'uninstall'
    if (Test-SetupResult $plan $personal $separate @() 0) { throw 'Separate service removal rejected' }
    if (-not (Test-SetupResult $plan $personal $empty @() 0)) { throw 'Service loss accepted' }
    'Observer checks passed with synthetic snapshots.'
}

if ($Phase -eq 'selftest') { Test-ObservationRules; return }
if (-not $IsWindows -or -not [Environment]::Is64BitProcess) { throw 'Use x64 PowerShell in the disposable Windows VM' }
if (-not $Case -or $Case -match '^(CON|PRN|AUX|NUL|COM\d|LPT\d)$') { throw 'Choose a unique, non-reserved -Case' }
$admin = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $admin.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) { throw 'Run the observer in an elevated console for access to MSI logs' }
$dir = Split-Path -Parent $PSScriptRoot
foreach ($part in '.local','setup-vm',$Case) {
    $dir = Join-Path $dir $part
    if (Test-Path -LiteralPath $dir) {
        if ((Get-Item -LiteralPath $dir -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Output link refused' }
    } elseif ($Phase -eq 'before') {
        [void][IO.Directory]::CreateDirectory($dir)
    } else { throw 'Record before first' }
}

$baselinePath = Join-Path $dir 'before.json'
if ($Phase -eq 'before') {
    if (-not $Mode -or -not $Scenario) { throw 'Specify -Mode and -Scenario' }
    if (-not $Launch) { $Launch = switch ($Scenario) { 'install' {'visible'} 'uninstall' {'none'} default {'preserve'} } }
    $servicePolicy = $ExpectedService
    $startPolicy = $ExpectedStart
    if ($Mode -eq 'user') {
        $servicePolicy = $startPolicy = 'preserve'
    } elseif ($Scenario -eq 'uninstall') {
        $servicePolicy = $startPolicy = 'Absent'
    } elseif ($Scenario -eq 'install') {
        if (-not $servicePolicy) { $servicePolicy = 'Running' }
        if (-not $startPolicy) { $startPolicy = 'Auto' }
    } else {
        $servicePolicy = $startPolicy = 'preserve'
    }
    $plan = @{ mode = $Mode; scenario = $Scenario; version = $ExpectedVersion; launch = $Launch
               service = $servicePolicy; start = $startPolicy; wizard = $Wizard }
    Save-Observation $baselinePath @{ plan = $plan; baseline = Get-SetupSnapshot $Mode }
    "Recorded baseline for $Case. Start watch, then perform the manual test."
    return
}
if ($Phase -eq 'watch') { Watch-Setup $dir; return }
$data = Get-Content -Raw -LiteralPath $baselinePath | ConvertFrom-Json
$current = Get-SetupSnapshot $data.plan.mode
$evidence = @(Get-SetupEvidence $data.baseline.at)
$errors = @(Test-SetupResult $data.plan $data.baseline $current $evidence $SetupExitCode)
Save-Observation (Join-Path $dir 'after.json') @{
    snapshot = $current; evidence = $evidence; failures = $errors; installerExitCode = $SetupExitCode
}
if ($errors.Count) { throw ($errors -join ', ') }
"Snapshot checks passed for $Case. Review timings under .local/setup-vm/$Case."
