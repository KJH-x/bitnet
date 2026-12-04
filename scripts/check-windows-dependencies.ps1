param(
    [Parameter(Mandatory)][string]$Directory,
    [ValidateSet('x86','x64','arm64')][string]$Arch
)
$ErrorActionPreference='Stop'
$vswhere=Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs=(& $vswhere -latest -prerelease -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath | Select-Object -First 1)
$version=(Get-Content (Join-Path $vs 'VC\Auxiliary\Build\Microsoft.VCToolsVersion.default.txt') -Raw).Trim()
$dumpbin=Join-Path $vs "VC\Tools\MSVC\$version\bin\Hostx64\x64\dumpbin.exe"
foreach($name in @('bitengine','bitctl','bitmaint','bitnet-gui','bitnet-tray','bitnet-tui','bitnet-web')) {
    $binary=Join-Path $Directory "$name.exe"
    if($Arch) {
        $expected=@{x86=0x014c;x64=0x8664;arm64=0xaa64}[$Arch]
        $reader=[IO.BinaryReader]::new([IO.File]::OpenRead($binary))
        try {
            if($reader.ReadUInt16() -ne 0x5a4d) {throw "Invalid executable header: $name"}
            $reader.BaseStream.Position=0x3c
            $reader.BaseStream.Position=$reader.ReadUInt32()
            if($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne $expected) {
                throw "$name is not a PE executable for $Arch"
            }
        } finally {$reader.Dispose()}
    }
    $imports=(& $dumpbin /nologo /dependents $binary) -join "`n"
    if($LASTEXITCODE) {throw "Cannot inspect imports: $name"}
    if($imports -match '(?i)\b(?:VCRUNTIME|MSVCP)\w*\.dll|api-ms-win-crt-') {throw "External MSVC/UCRT runtime dependency remains in $name"}
}
Write-Output 'Application binaries import no separately installed MSVC/UCRT runtime.'
