param(
    [Parameter(Mandatory)][string]$Directory,
    [ValidateSet('x86','x64','arm64')][string]$Arch
)
$ErrorActionPreference='Stop'
$vswhere=Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs=(& $vswhere -latest -prerelease -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath | Select-Object -First 1)
$version=(Get-Content (Join-Path $vs 'VC\Auxiliary\Build\Microsoft.VCToolsVersion.default.txt') -Raw).Trim()
$dumpbin=Join-Path $vs "VC\Tools\MSVC\$version\bin\Hostx64\x64\dumpbin.exe"
$workspaceVersion=(& python "$PSScriptRoot\package-version.py")
if ($LASTEXITCODE) {throw 'Cannot read workspace version'}
$fixedVersion=($workspaceVersion -split '-')[0] + '.0'
# Read the linked executable directly. The shell's cached icon and MSI product
# version can both be present even if the executable ships without resources.
if (-not ('BitNet.IconCheck' -as [type])) {
    Add-Type -Namespace BitNet -Name IconCheck -MemberDefinition @'
        [System.Runtime.InteropServices.DllImport("shell32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
        public static extern uint ExtractIconEx(string path, int index, out IntPtr large, out IntPtr small, uint count);
        [System.Runtime.InteropServices.DllImport("user32.dll")]
        public static extern bool DestroyIcon(IntPtr icon);
'@
}
$descriptions=@{
    'bitnet-engine'='BitNet Background Service';
    'bitnet-cli'='BitNet Command Line';
    'bitnet-maint'='BitNet Maintenance Utility';
    'bitnet-gui'='BitNet Desktop Client';
    'bitnet-tray'='BitNet System Tray';
    'bitnet-tui'='BitNet Terminal Client';
    'bitnet-web'='BitNet Log Viewer'
}
foreach($name in @('bitnet-engine','bitnet-cli','bitnet-maint','bitnet-gui','bitnet-tray','bitnet-tui','bitnet-web')) {
    $binary=Join-Path $Directory "$name.exe"
    $info=[Diagnostics.FileVersionInfo]::GetVersionInfo((Resolve-Path -LiteralPath $binary).Path)
    if ($info.ProductName -cne 'BitNet' -or $info.CompanyName -cne 'BitNet Contributors' -or
        $info.FileDescription -cne $descriptions[$name] -or $info.InternalName -cne $name -or
        $info.OriginalFilename -cne "$name.exe" -or $info.FileVersion -cne $workspaceVersion -or
        $info.ProductVersion -cne $workspaceVersion -or
        "$($info.FileMajorPart).$($info.FileMinorPart).$($info.FileBuildPart).$($info.FilePrivatePart)" -ne $fixedVersion -or
        "$($info.ProductMajorPart).$($info.ProductMinorPart).$($info.ProductBuildPart).$($info.ProductPrivatePart)" -ne $fixedVersion) {
        throw "Missing or inconsistent VERSIONINFO in $name.exe (expected $workspaceVersion)"
    }
    $large=$small=[IntPtr]::Zero
    try {
        $count=[BitNet.IconCheck]::ExtractIconEx($info.FileName,0,[ref]$large,[ref]$small,1)
        if ($count -eq 0 -or $count -eq [uint32]::MaxValue -or
            $large -eq [IntPtr]::Zero -or $small -eq [IntPtr]::Zero) {
            throw "Missing large or small icon at index 0 in $name.exe"
        }
    } finally {
        if ($large -ne [IntPtr]::Zero) {[void][BitNet.IconCheck]::DestroyIcon($large)}
        if ($small -ne [IntPtr]::Zero) {[void][BitNet.IconCheck]::DestroyIcon($small)}
    }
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
Write-Output "Checked application icons and VERSIONINFO ($workspaceVersion)."
Write-Output 'Application binaries import no separately installed MSVC/UCRT runtime.'
