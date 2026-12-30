param(
    [ValidateSet('x86','x64','arm64')][string]$Arch='x64',
    [string]$Version, [switch]$Development,
    [string]$SecretKey=$env:BITNET_RELEASE_SECRET_KEY_FILE,
    [string]$PublicKey=$env:BITNET_RELEASE_PUBLIC_KEY_FILE,
    [string]$Wix=$env:BITNET_WIX,
    [string]$Minisign=$env:BITNET_MINISIGN,
    [string]$MakeNsis=$env:BITNET_MAKENSIS,
    [switch]$SkipBuild,
    [switch]$ServiceTestBaseline,
    [ValidateSet('All','Service','Clients','Final')][string]$Phase='All',
    [string]$OutputDirectory,
    [string]$SignedInputsDir,
    [string]$PayloadDir
)
$ErrorActionPreference='Stop'
$root=[IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$sourceVersion=(& python "$PSScriptRoot\package-version.py" --for-package)
if($LASTEXITCODE) {throw 'No new package version is available'}
if(-not $Version) {$Version=$sourceVersion}
if($Version -notmatch '^\d+\.\d+\.\d+(-[0-9A-Za-z][0-9A-Za-z.-]*)?$' -or $sourceVersion -ne $Version) {throw 'Package version must match workspace.package.version; update source before building a release'}
# Windows Installer has no pre-release concept: author the numeric core and keep
# the pre-release marker in the file names, output directory and build-info.
$msiVersion=($Version -split '-')[0]
$detached=$Phase -ne 'All'
if($detached) {
    if($Development -or $SecretKey -or $env:BITNET_SIGNING_SECRET -or $env:BITNET_RELEASE_SIGNING_KEY) {throw 'Detached Windows assembly must not receive signing secrets'}
    if(-not $OutputDirectory) {throw 'Detached Windows assembly requires -OutputDirectory'}
    if($Version -notmatch '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') {throw 'Detached Windows assembly requires a stable release version'}
    if($Phase -ne 'Service' -and -not $SignedInputsDir) {throw 'This Windows assembly phase requires -SignedInputsDir'}
}
if($PayloadDir -and -not $SkipBuild) {throw '-PayloadDir requires -SkipBuild'}
$out=if($OutputDirectory) {[IO.Path]::GetFullPath($OutputDirectory)} else {Join-Path $root "dist\BitNet-$Version-windows-$Arch"}
if(Test-Path -LiteralPath "$out\SHA256SUMS") {throw "Packages already exist for $Version; increment the version before packaging again"}
if($detached) {
    & python "$PSScriptRoot\native-package-payload.py" init-output --output $out
    if($LASTEXITCODE) {throw 'Detached Windows assembly requires a safe, empty output directory'}
}
$tools=Join-Path $root '.local\tools'
if(-not $Minisign) {$Minisign=Join-Path $tools 'minisign\minisign-win64\x86_64\minisign.exe'}
if(-not $MakeNsis) {$MakeNsis=Join-Path $tools 'nsis-3.13\makensis.exe'}
if(-not $Wix) {$Wix=Join-Path $tools 'wix-msi-source\wix.dll'}
$requiredTools=@()
if($Phase -ne 'Service') {$requiredTools+=@($Minisign)}
if($Phase -in @('All','Final')) {$requiredTools+=@($MakeNsis)}
if($Phase -ne 'Final') {$requiredTools+=@($Wix)}
foreach($tool in $requiredTools) {if(-not (Test-Path -LiteralPath $tool -PathType Leaf)) {throw "Build tool missing: $tool"}}
if($Development) {
    $keys=Join-Path $root '.local\release-keys'
    New-Item -ItemType Directory -Force $keys | Out-Null
    $identity=[Security.Principal.WindowsIdentity]::GetCurrent().User
    & "$env:SystemRoot\System32\icacls.exe" $keys '/inheritance:r' '/grant:r' "*$($identity.Value):(OI)(CI)F" '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' *> $null
    if($LASTEXITCODE) {throw 'Cannot protect the development signing-key directory'}
    $SecretKey=Join-Path $keys 'development.key'; $PublicKey=Join-Path $keys 'development.pub'
    if(-not (Test-Path $SecretKey)) {
        & $Minisign -G -W -s $SecretKey -p $PublicKey *> $null
        if($LASTEXITCODE) {throw 'Development signing key generation failed'}
    }
}
if(-not $PublicKey -or -not (Test-Path -LiteralPath $PublicKey -PathType Leaf)) {throw 'Public signing key file is missing'}
if(-not $detached -and (-not $SecretKey -or -not (Test-Path -LiteralPath $SecretKey -PathType Leaf))) {
    throw 'Provide release key files or explicitly use -Development'
}
$publicLines=@(Get-Content -LiteralPath $PublicKey | Where-Object {$_ -and -not $_.StartsWith('untrusted comment:')} | ForEach-Object {[string]$_})
if($publicLines.Count -ne 1 -or $publicLines[0] -cnotmatch '^[A-Za-z0-9+/=]{56}$') {throw 'Expected a Minisign public-key file'}
$env:BITNET_RELEASE_PUBLIC_KEY=$publicLines[0]
$triple=@{x86='i686-pc-windows-msvc';x64='x86_64-pc-windows-msvc';arm64='aarch64-pc-windows-msvc'}[$Arch]
$clientPrograms=@('bitnet-engine','bitnet-cli','bitnet-maint','bitnet-gui','bitnet-tray','bitnet-tui','bitnet-web')
$sourceRecord=Join-Path $root ".local\source-before-$Arch.json"
$fingerprint=(& python "$PSScriptRoot\fingerprint-source.py" --write $sourceRecord) | ConvertFrom-Json
if($LASTEXITCODE) {throw 'Cannot fingerprint application source'}
$stage=if($PayloadDir) {[IO.Path]::GetFullPath($PayloadDir)} else {Join-Path $root "target\$triple\release"}
if($PayloadDir) {
    & python "$PSScriptRoot\native-package-payload.py" verify --platform windows --arch $Arch --source $stage
    if($LASTEXITCODE) {throw 'Raw Windows release payload differs from the build handoff'}
}
if(-not $SkipBuild) {
    Push-Location $root
    try {
        & cargo build --locked --release --target $triple -p bitnet-runtime -p bitnet-cli -p bitnet-gui -p bitnet-desktop -p bitnet-tui -p bitnet-web --bins
        if($LASTEXITCODE) {throw 'Release binary build failed'}
    } finally {Pop-Location}
    & python "$PSScriptRoot\fingerprint-source.py" --check $sourceRecord --write "$stage\bitnet-build-source.json" | Out-Null
    if($LASTEXITCODE) {throw 'Source changed while compiling release binaries'}
} else {
    & python "$PSScriptRoot\fingerprint-source.py" --check "$stage\bitnet-build-source.json" | Out-Null
    if($LASTEXITCODE) {throw 'Existing binaries are not attested to the current source; rebuild without -SkipBuild'}
}
foreach($name in $clientPrograms) {if(-not (Test-Path "$stage\$name.exe")) {throw "Missing release binary: $name"}}
& "$PSScriptRoot\check-windows-dependencies.ps1" -Directory $stage -Arch $Arch
if(-not [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes("$stage\bitnet-maint.exe")).Contains($publicLines[0])) {
    throw 'bitnet-maint was not compiled with this release public key; rebuild without -SkipBuild'
}
New-Item -ItemType Directory -Force $out | Out-Null
$licenses=Join-Path $root "build\licenses\windows-$Arch"
& python "$PSScriptRoot\generate-notices.py" --target $triple --output-dir $licenses --strict
if($LASTEXITCODE) {throw 'Third-party notices generation failed'}
if($Phase -in @('All','Clients')) {& "$PSScriptRoot\build-windows-actions.ps1" -Arch $Arch}
function WixBuild([string]$Source,[string]$Output,[string[]]$Definitions) {
    $args=@('build',$Source,'-arch',$Arch,'-o',$Output,'-pdbtype','none')
    $args+=$Definitions
    if($Wix.EndsWith('.dll')) {& "$tools\dotnet-9.0.300\dotnet.exe" $Wix @args} else {& $Wix @args}
    if($LASTEXITCODE) {throw "MSI build failed: $Source"}
}
$service=Join-Path $out "BitNet-$Version-windows-$Arch-Service.msi"
$client=Join-Path $out "BitNet-$Version-windows-$Arch-Client.msi"
$clientMachine=Join-Path $out "BitNet-$Version-windows-$Arch-ClientMachine.msi"
$hash=[Security.Cryptography.SHA1]::Create().ComputeHash([Text.Encoding]::Unicode.GetBytes('BITNET'))
$parts=0..4 | ForEach-Object {[BitConverter]::ToUInt32($hash,$_ * 4)}
$sid='S-1-5-80-'+($parts -join '-')
$sddl="D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;$sid)"
$programFiles=if($Arch -eq 'x86') {'ProgramFilesFolder'} else {'ProgramFiles64Folder'}
$nsisProgramFiles=if($Arch -eq 'x86') {'$PROGRAMFILES32'} else {'$PROGRAMFILES64'}
# Versioned files can lack MsiFileHash rows. Bind hashes to the signed
# database, so same-version repairs are checked against the actual bytes.
function Get-ExecutableHashes([string[]]$Programs) {
    $entries=foreach($program in $Programs) {
        $file="$program.exe"
        $digest=(Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $stage $file)).Hash
        "${file}:$digest"
    }
    return ($entries -join ',')
}
$definitions=@('-d',"Version=$msiVersion",'-d',"Stage=$stage")
function ProductCode([string]$Kind) {
    $bytes=[Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes("top.nsapi.bitnet/$Kind/$Version/$Arch"))
    $guidBytes=New-Object byte[] 16; [Array]::Copy($bytes,$guidBytes,16)
    return [Guid]::new($guidBytes).ToString('B').ToUpperInvariant()
}
$definitions+=@('-d',"ServiceProductCode=$(ProductCode 'service')")
$definitions+=@('-d',"UninstallActions=$root\build\windows-actions-$Arch\BitNetUninstallActions.dll")
$definitions+=@('-d',"ProjectLicense=$root\LICENSE",'-d',"GatewayNotice=$root\crates\bitnet-gateway\NOTICE",'-d',"ThirdPartyNotices=$licenses\THIRD-PARTY-NOTICES.txt",'-d',"ThirdPartyMetadata=$licenses\THIRD-PARTY-NOTICES.json")
$definitions+=@('-d',"FontLicense=$root\crates\bitnet-gui\assets\fonts\LICENSE.txt")
function SignPackage([string]$Package) {
    & $Minisign -S -s $SecretKey -m $Package -x "$Package.minisig" -t "BitNet $Version Windows $Arch" *> $null
    if($LASTEXITCODE) {throw "Release artifact signing failed: $Package"}
    & $Minisign -V -p $PublicKey -m $Package -x "$Package.minisig" *> $null
    if($LASTEXITCODE) {throw "Release artifact signature self-check failed: $Package"}
}
if($Phase -in @('All','Service')) {
    $serviceDefinitions=$definitions+@('-d',"ProgramFilesId=$programFiles",'-d',"ServiceDataSddl=$sddl",'-d',"ExecutableHashes=$(Get-ExecutableHashes @('bitnet-engine','bitnet-maint'))")
    WixBuild "$root\installers\windows\Service.wxs" $service $serviceDefinitions
    if($ServiceTestBaseline) {
        # A different product in the same upgrade family. Keep it out of all
        # signing, distribution and native handoff directories.
        $fixture=Join-Path $root "target\service-test-$Arch\baseline.msi"
        [void](New-Item -ItemType Directory -Force -Path (Split-Path $fixture))
        $baseline=$serviceDefinitions -replace '^Version=.*$', 'Version=0.0.1' -replace '^ServiceProductCode=.*$', "ServiceProductCode=$([guid]::NewGuid().ToString('B').ToUpperInvariant())"
        WixBuild "$root\installers\windows\Service.wxs" $fixture $baseline
    }
    if($detached) {
        Write-Output "Staged Windows Service MSI for detached signing: $service"
        return
    }
    SignPackage $service
}
if($detached) {
    $importDir=if($Phase -eq 'Final') {$out} else {Join-Path $root "build\windows-signed-inputs-$Arch-$([Guid]::NewGuid().ToString('N'))"}
    & python "$PSScriptRoot\native-package-payload.py" import-signed --platform windows --arch $Arch --version $Version --phase ($Phase.ToLowerInvariant()) --source $SignedInputsDir --output $importDir --minisign $Minisign --public-key $PublicKey
    if($LASTEXITCODE) {throw 'The signed Windows assembly inputs could not be verified'}
    $service=Join-Path $importDir "BitNet-$Version-windows-$Arch-Service.msi"
}
if($Phase -in @('All','Clients')) {
    $clientDefinitions=$definitions+@('-d',"ExecutableHashes=$(Get-ExecutableHashes $clientPrograms)",'-d',"ServiceMsi=$service",'-d',"ServiceSignature=$service.minisig",'-d',"ClientProgramFiles=$programFiles")
    WixBuild "$root\installers\windows\Client.wxs" $client ($clientDefinitions+@('-d','ClientScope=perUser','-d',"ClientProductCode=$(ProductCode 'client')"))
    WixBuild "$root\installers\windows\Client.wxs" $clientMachine ($clientDefinitions+@('-d','ClientScope=perMachine','-d',"ClientProductCode=$(ProductCode 'client-machine')"))
    if($detached) {
        Write-Output "Staged Windows Client MSIs for detached signing: $out"
        return
    }
    SignPackage $client
    SignPackage $clientMachine
}
& "$PSScriptRoot\inspect-windows-packages.ps1" -Directory $out
$setup=Join-Path $out "BitNetSetup-$Version-windows-$Arch.exe"
$setupDefinitions=@(
    "/DCLIENT_MSI=$client", "/DCLIENT_MSI_SIGNATURE=$client.minisig",
    "/DCLIENT_MACHINE_MSI=$clientMachine", "/DCLIENT_MACHINE_MSI_SIGNATURE=$clientMachine.minisig",
    "/DSERVICE_MSI=$service", "/DSERVICE_MSI_SIGNATURE=$service.minisig",
    "/DSETUP_MAINT=$stage\bitnet-maint.exe", "/DVERSION=$Version",
    "/DPROGRAM_FILES_VAR=$nsisProgramFiles", "/DOUTPUT=$setup"
)
& $MakeNsis /INPUTCHARSET UTF8 @setupDefinitions "$root\installers\windows\Setup.nsi"
if($LASTEXITCODE) {throw 'NSIS wrapper build failed'}
$portable=Join-Path $root "build\portable-windows-$Arch-$([Guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Force "$portable\licenses","$portable\packages" | Out-Null
foreach($name in $clientPrograms) {Copy-Item "$stage\$name.exe" $portable}
Copy-Item "$root\LICENSE" "$portable\licenses\LICENSE"
Copy-Item "$root\crates\bitnet-gateway\NOTICE" "$portable\licenses\GATEWAY-NOTICE.txt"
Copy-Item "$root\crates\bitnet-gui\assets\fonts\LICENSE.txt" "$portable\licenses\FONT-OFL.txt"
Copy-Item "$licenses\THIRD-PARTY-NOTICES.*" "$portable\licenses"
Copy-Item $service "$portable\packages\Service.msi"
Copy-Item "$service.minisig" "$portable\packages\Service.msi.minisig"
$zip=Join-Path $out "BitNet-$Version-windows-$Arch.zip"
Compress-Archive -Path "$portable\*" -DestinationPath $zip -CompressionLevel Optimal -Force
& python "$PSScriptRoot\native-package-payload.py" verify-windows-zip --archive $zip --service $service
if($LASTEXITCODE) {throw 'Full ZIP must preserve the signed offline service and remain separate from Portable mode'}
$portableExe=Join-Path $out "BitNetPortable-$Version-windows-$Arch.exe"
$payloadHashes=$clientPrograms | ForEach-Object {
    (Get-FileHash -LiteralPath "$portable\$_.exe" -Algorithm SHA256).Hash
}
$payloadBytes=[Text.Encoding]::ASCII.GetBytes(($payloadHashes -join ':'))
$payloadHash=[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($payloadBytes))
& $MakeNsis /INPUTCHARSET UTF8 "/DSTAGE=$portable" "/DOUTPUT=$portableExe" "/DPAYLOAD_ID=$Version-$Arch-$payloadHash" "$root\installers\windows\Portable.nsi"
if($LASTEXITCODE) {throw 'NSIS portable wrapper build failed'}
if(-not $detached) {foreach($asset in @($setup,$zip,$portableExe)) {SignPackage $asset}}
@($service,$client,$clientMachine,$setup,$zip,$portableExe) | ForEach-Object {$item=Get-Item $_; "{0}  {1}" -f (Get-FileHash $_ -Algorithm SHA256).Hash.ToLowerInvariant(),$item.Name} | Set-Content -Encoding ascii "$out\SHA256SUMS"
Copy-Item -LiteralPath "$stage\bitnet-build-source.json" -Destination "$out\build-source.json"
$buildInfo=@{
    version=$Version; os='windows'; arch=$Arch; profile='full'; target=$triple
    rustc=(& rustc --version --verbose) -join "`n"
    development=[bool]$Development; renderer='vello-cpu'; mcp_bridge_included=$true
    public_key=$publicLines[0]; source_sha256=$fingerprint.source_sha256
    wix_source='7.0.0/b8977d6f88e7b68e000bac226a2814f236770570'
    static_crt_imports_checked=$true; installation_tested=$false
}
if($PayloadDir) {
    $buildInfo.native_payload_sha256=(Get-FileHash -LiteralPath "$stage\native-payload.json" -Algorithm SHA256).Hash.ToLowerInvariant()
}
$buildInfo | ConvertTo-Json | Set-Content -Encoding utf8 "$out\build-info.json"
if($detached) {
    Write-Output "Assembled Windows packages for detached final signing: $out"
} else {
    Write-Output "Built and signature-checked Windows packages: $out. Nothing was installed."
}
