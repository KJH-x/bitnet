param([Parameter(Mandatory)][string]$Directory)
$ErrorActionPreference='Stop'
$directoryPath=(Resolve-Path -LiteralPath $Directory).Path
$installer=New-Object -ComObject WindowsInstaller.Installer
function OpenPackage([string]$Kind) {
    $packages=@(Get-ChildItem -LiteralPath $directoryPath -File | Where-Object {
        $_.Name -eq "$Kind.msi" -or $_.Name -like "BitNet-*-$Kind.msi"
    })
    if($packages.Count -ne 1) {throw "Expected one $Kind MSI"}
    return $installer.OpenDatabase($packages[0].FullName,0)
}
$client=OpenPackage Client
$clientMachine=OpenPackage ClientMachine
$service=OpenPackage Service
function Property($Database,[string]$Name) {
    $view=$Database.OpenView("SELECT ``Value`` FROM ``Property`` WHERE ``Property`` = '$Name'")
    [void]$view.Execute(); $record=$view.Fetch()
    if($record) {return [string]$record.StringData(1)}
    return ''
}
if((Property $client 'UpgradeCode') -ne '{81E2553E-095D-49AF-A95A-B0FD47A3E61E}' -or
   (Property $clientMachine 'UpgradeCode') -ne '{A15D7695-F2DE-4C62-B2C7-C7791F7A94EB}' -or
   (Property $service 'UpgradeCode') -ne '{7FBA8135-7341-4F91-A39E-615190032EA2}') {throw 'MSI UpgradeCode mismatch'}
if((Property $client 'ALLUSERS') -ne '' -or (Property $clientMachine 'ALLUSERS') -ne '1' -or
   (Property $service 'ALLUSERS') -ne '1') {throw 'Client/service installation scope mismatch'}
foreach($database in @($client,$clientMachine,$service)) {
    if((Property $database 'MSIFASTINSTALL') -ne '1') {throw 'Expected MSIFASTINSTALL=1 for every BitNet package'}
    if((Property $database 'DISABLEROLLBACK') -ne '') {throw 'MSI rollback must remain enabled'}
}
$products=@($client,$clientMachine,$service) | ForEach-Object {Property $_ 'ProductCode'} | Sort-Object -Unique
if($products.Count -ne 3 -or $products -contains '') {throw 'Client/service ProductCode must be independent'}
foreach($database in @($client,$clientMachine)) {
    if((Property $database 'MSIRMSHUTDOWN') -ne '0' -or (Property $database 'MSIDISABLERMRESTART') -ne '0') {throw 'Client updates must allow graceful Restart Manager shutdown and application restart'}
    $view=$database.OpenView('SELECT `Action`,`Type`,`Source`,`Target` FROM `CustomAction`'); $view.Execute(); $removeRestartAction=''
    while($record=$view.Fetch()) {
        if($record.IntegerData(2) -eq 51 -and $record.StringData(3) -eq 'MSIDISABLERMRESTART' -and $record.StringData(4) -eq '1') {$removeRestartAction=[string]$record.StringData(1)}
    }
    if(-not $removeRestartAction) {throw 'Client removal must disable application restart'}
    $view=$database.OpenView("SELECT ``Condition``,``Sequence`` FROM ``InstallExecuteSequence`` WHERE ``Action`` = '$removeRestartAction'"); $view.Execute(); $record=$view.Fetch()
    if(-not $record -or $record.StringData(1) -ne 'REMOVE = "ALL" AND NOT UPGRADINGPRODUCTCODE') {throw 'Application restart must be disabled only on explicit removal'}
    $removeRestartSequence=$record.IntegerData(2)
    $view=$database.OpenView('SELECT `Sequence` FROM `InstallExecuteSequence` WHERE `Action` = ''InstallValidate'''); $view.Execute(); $record=$view.Fetch()
    if(-not $record -or $removeRestartSequence -ge $record.IntegerData(1)) {throw 'Application restart removal policy must precede Restart Manager resource validation'}

    $view=$database.OpenView('SELECT `Directory_`,`Target`,`Arguments` FROM `Shortcut` WHERE `Shortcut` = ''StartMenu'''); $view.Execute(); $record=$view.Fetch()
    if(-not $record -or $record.StringData(1) -ne 'BitNetMenu' -or $record.StringData(2) -ne '[#TrayExe]' -or $record.StringData(3) -ne '--show') {throw 'Start-menu shortcut must launch the tray with --show'}
    $view=$database.OpenView('SELECT `PropVariantValue` FROM `MsiShortcutProperty` WHERE `PropertyKey` = ''System.AppUserModel.ID'''); $view.Execute(); $record=$view.Fetch()
    if(-not $record -or $record.StringData(1) -ne 'top.nsapi.bitnet.gui') {throw 'Client notification AUMID is absent'}
    $view=$database.OpenView('SELECT `Level` FROM `Feature` WHERE `Feature` = ''DesktopShortcut'''); $view.Execute(); $record=$view.Fetch()
    if(-not $record -or $record.IntegerData(1) -ne 2) {throw 'Desktop shortcut must be explicitly selected'}
    $view=$database.OpenView('SELECT `Directory_`,`Target`,`Arguments`,`Component_` FROM `Shortcut` WHERE `Shortcut` = ''Desktop'''); $view.Execute(); $record=$view.Fetch()
    if(-not $record -or $record.StringData(1) -ne 'DesktopFolder' -or $record.StringData(2) -ne '[#TrayExe]' -or $record.StringData(3) -ne '--show' -or $record.StringData(4) -ne 'DesktopShortcutComponent') {throw 'Desktop shortcut must respect the install scope and launch the tray'}
    $view=$database.OpenView('SELECT `Root`,`Value` FROM `Registry` WHERE `Name` = ''ClientInstallDir'''); $view.Execute(); $record=$view.Fetch()
    $root=if((Property $database 'ALLUSERS') -eq '1') {-1} else {1}
    if(-not $record -or $record.IntegerData(1) -ne $root -or $record.StringData(2) -ne '[ClientDir]') {throw 'Client location registry entry has the wrong context'}
    $view=$database.OpenView('SELECT `Directory_Parent` FROM `Directory` WHERE `Directory` = ''ClientDir'''); $view.Execute(); $record=$view.Fetch()
    $parents=if($root -eq -1) {@('ProgramFilesFolder','ProgramFiles64Folder')} else {@('ProgramsFolder')}
    if(-not $record -or $record.StringData(1) -notin $parents) {throw 'Client program directory has the wrong context'}
}
$clientFiles=@{}
$clientMachineFiles=@{}
$serviceFiles=@{}
foreach($entry in @(@{Database=$client; Files=$clientFiles},@{Database=$clientMachine; Files=$clientMachineFiles},@{Database=$service; Files=$serviceFiles})) {
    $view=$entry.Database.OpenView('SELECT `FileName` FROM `File`'); $view.Execute()
    while($record=$view.Fetch()) {
        $fileName=([string]$record.StringData(1) -split '\|')[-1]
        $entry.Files[$fileName]=$true
    }
}
if(Compare-Object ($clientFiles.Keys | Sort-Object) ($clientMachineFiles.Keys | Sort-Object)) {throw 'The two client installers must install the same files'}
$servicePrograms = @('bitnet-engine.exe','bitnet-maint.exe')
$clientPrograms = $servicePrograms + @('bitnet-cli.exe','bitnet-gui.exe','bitnet-tray.exe','bitnet-tui.exe','bitnet-web.exe')
foreach ($pair in @(@{ Files=$clientFiles; Expected=$clientPrograms }, @{ Files=$serviceFiles; Expected=$servicePrograms })) {
    $programs = @($pair.Files.Keys | Where-Object { $_ -like '*.exe' })
    if (Compare-Object $pair.Expected $programs -CaseSensitive) { throw 'MSI executable set mismatch' }
}
if($clientFiles.ContainsKey('bitnet.portable') -or $serviceFiles.ContainsKey('bitnet.portable')) {throw 'Only the Portable launcher may create the Portable mode marker'}
foreach($fileName in @('bitnet-tray.exe','bitnet-tui.exe','bitnet-web.exe','FONT-OFL.txt','Service.msi','Service.msi.minisig')) {
    if(-not $clientFiles.ContainsKey($fileName) -or $serviceFiles.ContainsKey($fileName)) {throw "Unexpected MSI ownership: $fileName"}
}
$view=$service.OpenView('SELECT `Name`,`Arguments`,`StartName` FROM `ServiceInstall`'); $view.Execute(); $record=$view.Fetch()
if(-not $record -or $record.StringData(1) -ne 'BitNet' -or $record.StringData(2) -ne '--service' -or $record.StringData(3) -ne 'NT SERVICE\BitNet') {throw 'SCM service identity/arguments mismatch'}
$view=$service.OpenView('SELECT `Condition` FROM `InstallExecuteSequence` WHERE `Action` = ''StartServices'''); $view.Execute(); $record=$view.Fetch()
if(-not $record -or $record.StringData(1) -ne 'NOT (BITNET_SETUP_DEFER_START = "1")' -or
   (Property $service 'SecureCustomProperties').Split(';') -notcontains 'BITNET_SETUP_DEFER_START') {throw 'Setup must be able to defer the initial service start'}
$view=$service.OpenView('SELECT `Action` FROM `InstallExecuteSequence` WHERE `Action` = ''MsiConfigureServices''')
$view.Execute()
if($view.Fetch()) {throw 'Service MSI must leave recovery configuration to bitnet-maint after installation'}
$view=$service.OpenView('SELECT `SDDLText` FROM `MsiLockPermissionsEx`'); $view.Execute(); $record=$view.Fetch()
if(-not $record) {throw 'Protected service-data ACL is absent'}
$sddl=[string]$record.StringData(1)
if(-not $sddl.StartsWith('D:P') -or -not $sddl.Contains('S-1-5-80-') -or $sddl.Contains(';;;WD)') -or $sddl.Contains(';;;AU)') -or $sddl.Contains(';;;BU)')) {throw 'Unsafe service-data DACL'}
$componentGuids=@{}
foreach($database in @($client,$clientMachine,$service)) {
    $view=$database.OpenView('SELECT `ComponentId` FROM `Component`'); $view.Execute()
    while($record=$view.Fetch()) {
        $guid=[string]$record.StringData(1)
        if($componentGuids.ContainsKey($guid)) {throw 'Components with separate installation scopes unexpectedly share a GUID'}
        $componentGuids[$guid]=$true
    }
}
$view=$client.OpenView('SELECT `Condition` FROM `InstallExecuteSequence` WHERE `Action` = ''RemoveUserStartup'''); $view.Execute(); $record=$view.Fetch()
if(-not $record -or $record.StringData(1) -ne 'REMOVE = "ALL" AND NOT UPGRADINGPRODUCTCODE') {throw 'Startup cleanup must run only on explicit removal, never a major upgrade'}
$view=$clientMachine.OpenView('SELECT `Condition` FROM `InstallExecuteSequence` WHERE `Action` = ''RemoveUserStartup'''); $view.Execute()
if($view.Fetch()) {throw 'Machine client removal must not change another installation''s user startup settings'}
foreach($database in @($client,$clientMachine,$service)) {
    $view=$database.OpenView('SELECT `Condition` FROM `LaunchCondition`'); $view.Execute(); $guarded=$false
    while($record=$view.Fetch()) {if($record.StringData(1) -eq 'NOT BITNET_NEWER_PRODUCT_FOUND OR BITNET_ALLOW_DOWNGRADE = "1"') {$guarded=$true}}
    if(-not $guarded) {throw 'Explicit rollback-only downgrade guard is absent'}
}
Write-Output 'Read-only MSI audit passed: independent client scopes and service, tray shortcuts, fixed virtual service identity and protected service data. No installation was performed.'
