# Exercise the real NSIS control flow with an inert helper and dummy payloads.
param([string]$MakeNsis=$env:BITNET_MAKENSIS)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (-not $MakeNsis) { $MakeNsis = "$root\.local\tools\nsis-3.13\makensis.exe" }
$work = "$root\.local\test-setup-preflight"
[void](New-Item -ItemType Directory -Path $work -Force)
$helper = "$work\fixture.exe"
$setup = "$work\test-setup.exe"
$stub = "$work\dummy.txt"
'fixture' | Set-Content -LiteralPath $stub -Encoding ASCII
@"
use std::{env, fs::OpenOptions, io::Write, process::exit};
fn main() {
    let action = env::args().nth(4).unwrap();
    let mut trace = OpenOptions::new().append(true).create(true)
        .open(env::var_os("BITNET_TEST_TRACE").unwrap()).unwrap();
    writeln!(trace, "{action}").unwrap();
    match action.as_str() {
        "setup-probe" => {
            println!("schema_version=2\npayload_version=0.0.1\ninstalled_version=\ninstalled_mode=");
            for key in ["client_msi_versions","machine_msi_versions","service_msi_versions",
                        "service_installed","service_running","service_autostart",
                        "service_status_known","running_images"] { println!("{key}="); }
            println!("process_revision={}", "0".repeat(64));
        },
        "setup-msi-ready" => exit(env::var("BITNET_TEST_READY").unwrap().parse().unwrap()),
        "setup-install" => exit(env::var("BITNET_TEST_INSTALL").unwrap().parse().unwrap()),
        "setup-finish" => {
            let args = env::args().collect::<Vec<_>>();
            assert!(args.windows(2).any(|pair| pair == ["--launch", "0"]));
        },
        _ => exit(99),
    }
}
"@ | Set-Content -LiteralPath "$work\fixture.rs" -Encoding ASCII
& rustc --edition=2021 "$work\fixture.rs" -o $helper
if ($LASTEXITCODE) { throw 'Fixture compilation failed' }
$definitions = foreach ($kind in 'CLIENT_MSI','CLIENT_MACHINE_MSI','SERVICE_MSI') {
    "/D$kind=$stub"
    "/D$($kind)_SIGNATURE=$stub"
}
& $MakeNsis /V2 /INPUTCHARSET UTF8 @definitions "/DSETUP_MAINT=$helper" /DVERSION=0.0.1 '/DPROGRAM_FILES_VAR=$PROGRAMFILES64' "/DOUTPUT=$setup" "$root\installers\windows\Setup.nsi"
if ($LASTEXITCODE) { throw 'NSIS compilation failed' }

function Test-SetupPath([string]$Mode, [int]$Ready, [int]$Install, [int]$Expected, [string]$Trace) {
    $start = [Diagnostics.ProcessStartInfo]::new($setup, "/S $Mode")
    $start.UseShellExecute = $false
    $start.WindowStyle = 'Hidden'
    $start.CreateNoWindow = $true
    $log = Join-Path $work "trace-$([guid]::NewGuid()).txt"
    $start.EnvironmentVariables['BITNET_TEST_TRACE'] = $log
    $start.EnvironmentVariables['BITNET_TEST_READY'] = "$Ready"
    $start.EnvironmentVariables['BITNET_TEST_INSTALL'] = "$Install"
    $start.EnvironmentVariables['TEMP'] = $work
    $start.EnvironmentVariables['TMP'] = $work
    $process = [Diagnostics.Process]::Start($start)
    if (-not $process.WaitForExit(30000)) { throw 'Setup fixture timed out' }
    $actions = ''
    if (Test-Path -LiteralPath $log) { $actions = (Get-Content -LiteralPath $log) -join ',' }
    if ($process.ExitCode -ne $Expected -or $actions -ne $Trace) {
        throw "$Mode ready=$Ready install=$Install returned $($process.ExitCode) [$actions], expected $Expected [$Trace]"
    }
    Write-Output "OK $Mode code=$Expected [$actions]"
}
$checked = 'setup-probe,setup-msi-ready'
Test-SetupPath '' 0 0 2 ''
Test-SetupPath '/uninstall' 0 0 2 ''
Test-SetupPath '/MODE=service /UNINSTALL' 0 0 2 ''
Test-SetupPath '/MODE=user' 1618 0 1618 $checked
Test-SetupPath '/MODE=service' 1 0 1 $checked
Test-SetupPath '/MODE=service' 0 1618 1618 "$checked,setup-install"
Test-SetupPath '/MODE=user' 0 0 0 "$checked,setup-install,setup-finish"
