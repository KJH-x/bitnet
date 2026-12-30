LangString RemovePersonal ${LANG_ENGLISH} "Remove BitNet for your account? Any separate system service will stay installed."
LangString RemovePersonal ${LANG_SIMPCHINESE} "卸载当前用户的 BitNet？独立安装的系统后台将保留。"
LangString RemoveMachine ${LANG_ENGLISH} "Remove the listed BitNet components for all users?"
LangString RemoveMachine ${LANG_SIMPCHINESE} "卸载以下 BitNet 组件？这会影响所有用户。"
LangString RemoveClientVersion ${LANG_ENGLISH} "Client"
LangString RemoveClientVersion ${LANG_SIMPCHINESE} "客户端"
LangString RemoveServiceVersion ${LANG_ENGLISH} "System service"
LangString RemoveServiceVersion ${LANG_SIMPCHINESE} "系统后台"
LangString RemoveNotice ${LANG_ENGLISH} "Settings and accounts will be kept. Verified apps may be forced to close after a timeout."
LangString RemoveNotice ${LANG_SIMPCHINESE} "保留设置和账号。已核实的进程超时后将强制关闭。"
LangString RemoveNone ${LANG_ENGLISH} "No installed BitNet components were found."
LangString RemoveNone ${LANG_SIMPCHINESE} "未找到已安装的 BitNet 组件。"
LangString RemoveDone ${LANG_ENGLISH} "The selected BitNet components have been removed."
LangString RemoveDone ${LANG_SIMPCHINESE} "已卸载选中的 BitNet 组件。"

Function RemoveBitNet
  StrCpy $InstallMode "service"
  Call CoreProbe
  ${If} $CoreError != ""
    Goto remove_failed
  ${EndIf}
  ${If} $InstalledVersion == ""
  ${AndIf} $CoreServiceVersion == ""
    SetErrorLevel 0
    MessageBox MB_OK|MB_ICONINFORMATION "$(RemoveNone)"
    Return
  ${EndIf}
  Call CoreCheckInstaller
  ${If} $InstallMode == "user"
    StrCpy $1 "$(RemovePersonal)"
  ${Else}
    StrCpy $1 "$(RemoveMachine)"
  ${EndIf}
  ${If} $InstalledVersion != ""
    StrCpy $1 "$1$\r$\n$(RemoveClientVersion) $InstalledVersion"
  ${EndIf}
  ${If} $InstallMode == "service"
  ${AndIf} $CoreServiceVersion != ""
    StrCpy $1 "$1$\r$\n$(RemoveServiceVersion) $CoreServiceVersion"
  ${EndIf}
  ; Never accept a truncated consent list.
  StrLen $2 "$1$\r$\n$\r$\n$(RemoveNotice)$\r$\n$RunningImages"
  IntOp $3 ${NSIS_MAX_STRLEN} - 1
  ${If} $2 >= $3
    StrCpy $CoreError "$(CoreInventoryTooLarge)"
    Goto remove_failed
  ${EndIf}
  MessageBox MB_YESNO|MB_ICONEXCLAMATION|MB_DEFBUTTON2 "$1$\r$\n$\r$\n$(RemoveNotice)$\r$\n$RunningImages" IDYES remove_approved
  SetErrorLevel 1602
  Return

remove_approved:
  Call CoreCheckInstaller
  !insertmacro CoreCopyRollback "Service.msi"
  nsExec::ExecToStack /MBCS '"$PLUGINSDIR\bitnet-maint.exe" --scope user --action setup-remove --mode $InstallMode --consent $CoreProcessRevision --interactive --nsis'
  Call CoreCommandResult
  ${If} $CoreExit != 0
    Goto remove_failed
  ${EndIf}
  SetErrorLevel 0
  MessageBox MB_OK|MB_ICONINFORMATION "$(RemoveDone)"
  Return

rollback_copy_failed:
  StrCpy $CoreError "$(CoreRollbackCopyFailed)"
remove_failed:
  Call SetCoreErrorLevel
  MessageBox MB_OK|MB_ICONSTOP "$CoreError"
FunctionEnd
