!include "StrFunc.nsh"
${Using:StrFunc} StrLoc
${Using:StrFunc} StrStr

Var CoreProbeRemaining
Var CoreProcessRevision
Var CoreRunningCount
Var CoreLastImageCharacter

LangString CoreReadFailed ${LANG_ENGLISH} "Could not read the installed BitNet state. Setup has not changed any installed components."
LangString CoreReadFailed ${LANG_SIMPCHINESE} "无法读取 BitNet 的安装状态，安装程序尚未更改任何已安装组件。"
LangString CoreInventoryTooLarge ${LANG_ENGLISH} "Too many BitNet processes to list. Close some BitNet instances before opening setup again."
LangString CoreInventoryTooLarge ${LANG_SIMPCHINESE} "正在运行的 BitNet 进程过多。请先关闭部分实例，再重新打开安装程序。"
LangString CoreExtractFailed ${LANG_ENGLISH} "Could not extract BitNet's installation files."
LangString CoreExtractFailed ${LANG_SIMPCHINESE} "无法提取 BitNet 安装文件。"
LangString CoreRollbackCopyFailed ${LANG_ENGLISH} "Could not copy the rollback files placed next to setup."
LangString CoreRollbackCopyFailed ${LANG_SIMPCHINESE} "无法复制安装程序旁边的回退文件。"
LangString CoreHelperFailed ${LANG_ENGLISH} "The BitNet maintenance tool did not complete."
LangString CoreHelperFailed ${LANG_SIMPCHINESE} "BitNet 维护工具未完成操作。"
LangString CoreProcessesFound ${LANG_ENGLISH} "BitNet processes found: $CoreRunningCount. The next page lists the processes that may need to close."
LangString CoreProcessesFound ${LANG_SIMPCHINESE} "找到 $CoreRunningCount 个 BitNet 进程。下一页列出安装期间可能需要关闭的进程。"
LangString CoreNoProcesses ${LANG_ENGLISH} "No BitNet processes are running."
LangString CoreNoProcesses ${LANG_SIMPCHINESE} "当前没有正在运行的 BitNet 进程。"

Function CoreProbe
  StrCpy $CoreError ""
  StrCpy $CoreExit 0
  StrCpy $InstalledVersion ""
  StrCpy $RunningImages ""
  StrCpy $CoreRunningCount 0
  StrCpy $CoreProcessRevision ""

  InitPluginsDir
  ClearErrors
  SetOutPath "$PLUGINSDIR"
  File /oname=bitmaint.exe "${SETUP_MAINT}"
  ${If} ${Errors}
    StrCpy $CoreExit 1
    StrCpy $CoreError "$(CoreExtractFailed)"
    Return
  ${EndIf}

  nsExec::ExecToStack /MBCS /TIMEOUT=10000 '"$PLUGINSDIR\bitmaint.exe" --scope user --action setup-probe --line'
  Call CoreCommandResult
  ${If} $CoreError != ""
    Return
  ${EndIf}
  ; ExecToStack clips silently at the NSIS string limit. The last field
  ; also has to be complete so a partial process list cannot earn consent.
  StrLen $1 $0
  IntOp $2 ${NSIS_MAX_STRLEN} - 1
  ${If} $1 >= $2
    Goto inventory_too_large
  ${EndIf}
  StrCpy $CoreProbeRemaining $0

  Push "schema_version="
  Call CoreReadField
  ${If} $0 != "2"
    Goto invalid_inventory
  ${EndIf}
  Push "payload_version="
  Call CoreReadField
  ${If} $0 != "${VERSION}"
    Goto invalid_inventory
  ${EndIf}
  Push "installed_version="
  Call CoreReadField
  IfErrors invalid_inventory
  StrCpy $InstalledVersion $0
  Push "installed_mode="
  Call CoreReadField
  IfErrors invalid_inventory
  ${If} $InstalledVersion == ""
    ${If} $0 != ""
      Goto invalid_inventory
    ${EndIf}
  ${ElseIf} $0 == "user"
    StrCpy $InstallMode "user"
  ${ElseIf} $0 == "service"
    StrCpy $InstallMode "service"
  ${Else}
    Goto invalid_inventory
  ${EndIf}

  ; These fields are reserved for installers that expose service detail.
  !macro CoreReadReserved Name
    Push "${Name}="
    Call CoreReadField
    IfErrors invalid_inventory
  !macroend
  !insertmacro CoreReadReserved "client_msi_versions"
  !insertmacro CoreReadReserved "machine_msi_versions"
  !insertmacro CoreReadReserved "service_msi_versions"
  !insertmacro CoreReadReserved "service_installed"
  !insertmacro CoreReadReserved "service_running"
  !insertmacro CoreReadReserved "service_autostart"
  !insertmacro CoreReadReserved "service_status_known"
  Push "running_images="
  Call CoreReadField
  IfErrors invalid_inventory
  Call CoreReadRunningImages
  IfErrors inventory_too_large
  Push "process_revision="
  Call CoreReadField
  IfErrors invalid_inventory
  ${If} $CoreProbeRemaining != ""
    Goto invalid_inventory
  ${EndIf}
  StrCpy $CoreProcessRevision $0
  StrLen $1 $CoreProcessRevision
  ${If} $1 != 64
    Goto invalid_inventory
  ${EndIf}
  StrCpy $1 0
  ${While} $1 < 64
    StrCpy $2 $CoreProcessRevision 1 $1
    ${StrStr} $3 "0123456789abcdef" "$2"
    ${If} $3 == ""
      Goto invalid_inventory
    ${EndIf}
    IntOp $1 $1 + 1
  ${EndWhile}
  ${If} $CoreRunningCount == 0
    StrCpy $UpgradeSummary "$(CoreNoProcesses)"
  ${Else}
    StrCpy $UpgradeSummary "$(CoreProcessesFound)"
  ${EndIf}
  Return

inventory_too_large:
  StrCpy $CoreExit 1
  StrCpy $CoreError "$(CoreInventoryTooLarge)"
  Return
invalid_inventory:
  StrCpy $CoreExit 1
  StrCpy $CoreError "$(CoreReadFailed)"
FunctionEnd

; Read one complete NAME=VALUE line. Input prefix is popped, value is in $0.
Function CoreReadField
  Pop $0
  StrLen $1 $0
  StrCpy $2 $CoreProbeRemaining $1
  ClearErrors
  StrCmpS $2 $0 0 invalid_field
  ${StrLoc} $2 "$CoreProbeRemaining" "$\n" ">"
  ${If} $2 == ""
  ${OrIf} $2 < $1
    Goto invalid_field
  ${EndIf}
  StrCpy $0 $CoreProbeRemaining $2
  IntOp $2 $2 + 1
  StrCpy $CoreProbeRemaining $CoreProbeRemaining "" $2
  StrCpy $3 $0 1 -1
  ${If} $3 == "$\r"
    StrCpy $0 $0 -1
  ${EndIf}
  StrCpy $0 $0 "" $1
  ClearErrors
  Return
invalid_field:
  StrCpy $0 ""
  SetErrors
FunctionEnd

Function CoreReadRunningImages
  StrLen $1 $0
  StrCpy $CoreLastImageCharacter ""
  StrCpy $2 0
  IntOp $4 ${NSIS_MAX_STRLEN} - 1
  ${If} $1 > 0
    StrCpy $CoreRunningCount 1
  ${EndIf}
  ${While} $2 < $1
    StrCpy $3 $0 1 $2
    ${If} $3 == "|"
      ${If} $2 == 0
        Goto unsafe_running_list
      ${EndIf}
      StrCmp $CoreLastImageCharacter "|" unsafe_running_list
      IntOp $CoreRunningCount $CoreRunningCount + 1
      StrCpy $3 "$\r$\n"
    ${Else}
      ${StrStr} $5 "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.-_ ()" "$3"
      ${If} $5 == ""
        Goto unsafe_running_list
      ${EndIf}
    ${EndIf}
    StrCpy $CoreLastImageCharacter $0 1 $2
    StrCpy $RunningImages "$RunningImages$3"
    StrLen $5 $RunningImages
    ${If} $5 >= $4
      Goto unsafe_running_list
    ${EndIf}
    IntOp $2 $2 + 1
  ${EndWhile}
  StrCmp $CoreLastImageCharacter "|" unsafe_running_list
  ClearErrors
  Return
unsafe_running_list:
  SetErrors
FunctionEnd

!macro CoreCopyRollback Name
  ${If} ${FileExists} "$EXEDIR\rollback\${Name}"
  ${AndIf} ${FileExists} "$EXEDIR\rollback\${Name}.minisig"
    ClearErrors
    CreateDirectory "$PLUGINSDIR\rollback"
    CopyFiles /SILENT /FILESONLY "$EXEDIR\rollback\${Name}" "$PLUGINSDIR\rollback"
    CopyFiles /SILENT /FILESONLY "$EXEDIR\rollback\${Name}.minisig" "$PLUGINSDIR\rollback"
    IfErrors rollback_copy_failed
  ${EndIf}
!macroend

Function CoreInstall
  ClearErrors
  SetOutPath "$PLUGINSDIR"
  File /oname=Client.msi "${CLIENT_MSI}"
  File /oname=Client.msi.minisig "${CLIENT_MSI_SIGNATURE}"
  File /oname=ClientMachine.msi "${CLIENT_MACHINE_MSI}"
  File /oname=ClientMachine.msi.minisig "${CLIENT_MACHINE_MSI_SIGNATURE}"
  File /oname=Service.msi "${SERVICE_MSI}"
  File /oname=Service.msi.minisig "${SERVICE_MSI_SIGNATURE}"
  IfErrors extraction_failed

  !insertmacro CoreCopyRollback "Client.msi"
  !insertmacro CoreCopyRollback "ClientMachine.msi"
  !insertmacro CoreCopyRollback "Service.msi"

  StrCpy $0 "--mode $InstallMode"
  ${If} $ApprovedClose == 1
  ${AndIf} $RunningImages != ""
  ${AndIfNot} ${Silent}
    StrCpy $0 "$0 --consent $CoreProcessRevision"
  ${EndIf}
  ${IfNot} ${Silent}
    StrCpy $0 "$0 --interactive"
  ${EndIf}
  nsExec::ExecToStack /MBCS '"$PLUGINSDIR\bitmaint.exe" --scope user --action setup-install $0'
  Call CoreCommandResult
  Return

extraction_failed:
  StrCpy $CoreExit 1
  StrCpy $CoreError "$(CoreExtractFailed)"
  Return
rollback_copy_failed:
  StrCpy $CoreExit 1
  StrCpy $CoreError "$(CoreRollbackCopyFailed)"
FunctionEnd

Function CoreFinish
  StrCpy $0 "--mode $InstallMode --desktop $DesktopShortcut --launch $LaunchApp --autostart $EnableAutostart --start-service $LaunchService"
  ${If} $InstalledVersion != ""
    StrCpy $0 "$0 --upgrade"
  ${EndIf}
  ${IfNot} ${Silent}
    StrCpy $0 "$0 --interactive"
  ${EndIf}
  nsExec::ExecToStack /MBCS '"$PLUGINSDIR\bitmaint.exe" --scope user --action setup-finish $0'
  Call CoreCommandResult
FunctionEnd

; Receive the nsExec pair. Preserve stdout in $0 for the successful probe.
Function CoreCommandResult
  Pop $CoreExit
  Pop $0
  StrCpy $CoreError ""
  ${If} $CoreExit == "error"
  ${OrIf} $CoreExit == "timeout"
    StrCpy $CoreExit 1
    StrCpy $CoreError "$(CoreHelperFailed)"
  ${ElseIf} $CoreExit != 0
    ${If} $0 == ""
      StrCpy $CoreError "$(CoreHelperFailed)"
    ${Else}
      StrCpy $CoreError "$0"
    ${EndIf}
  ${EndIf}
FunctionEnd
