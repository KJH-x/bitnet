Unicode true
RequestExecutionLevel user
SetCompressor /SOLID lzma
Name "BitNet"
OutFile "${OUTPUT}"

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "nsDialogs.nsh"

Var CommandLineMode
Var InstallMode
Var InstalledVersion
Var UpgradeSummary
Var RunningImages
Var ApprovedClose
Var LaunchApp
Var LaunchService
Var EnableAutostart
Var DesktopShortcut
Var CoreError
Var CoreExit

Var Dialog
Var AllUsersRadio
Var LaunchAppCheck
Var LaunchServiceCheck
Var AutostartCheck
Var ShortcutCheck

!insertmacro MUI_PAGE_WELCOME
Page custom ModePage ModeLeave
Page custom ComponentsPage CoreCheckInstaller
Page custom UpgradePage CoreCheckInstaller
Page custom RunningPage RunningLeave
!insertmacro MUI_PAGE_INSTFILES
Page custom FinishPage FinishLeave
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"

LangString ModeTitle ${LANG_ENGLISH} "Installation mode"
LangString ModeTitle ${LANG_SIMPCHINESE} "安装模式"
LangString ModeSubtitle ${LANG_ENGLISH} "Choose who can use BitNet on this computer."
LangString ModeSubtitle ${LANG_SIMPCHINESE} "选择这台电脑上的哪些用户可以使用 BitNet。"
LangString AllUsers ${LANG_ENGLISH} "Install for everyone (recommended)"
LangString AllUsers ${LANG_SIMPCHINESE} "为所有人安装（推荐）"
LangString AllUsersDescription ${LANG_ENGLISH} "Installs BitNet for every Windows account on this computer. The background service can connect to the campus network before anyone signs in."
LangString AllUsersDescription ${LANG_SIMPCHINESE} "这台电脑上的所有 Windows 账户都可以使用 BitNet，系统后台可在用户登录 Windows 前连接校园网。"
LangString Personal ${LANG_ENGLISH} "Install only for me"
LangString Personal ${LANG_SIMPCHINESE} "仅为自己安装"
LangString PersonalDescription ${LANG_ENGLISH} "Installs BitNet for your Windows account. It can connect after you sign in. Choose this mode on a shared computer."
LangString PersonalDescription ${LANG_SIMPCHINESE} "仅为当前 Windows 账户安装 BitNet，登录 Windows 后才能连接校园网，适合公用电脑。"
LangString ComponentsTitle ${LANG_ENGLISH} "Confirm components"
LangString ComponentsTitle ${LANG_SIMPCHINESE} "确认安装组件"
LangString ComponentsSubtitle ${LANG_ENGLISH} "Required components follow the installation mode."
LangString ComponentsSubtitle ${LANG_SIMPCHINESE} "所选安装模式决定需要安装哪些组件。"
LangString MachineComponents ${LANG_ENGLISH} "For everyone$\r$\n$\r$\n• BitNet desktop app and command-line tools for every Windows account$\r$\n• Required: system background service"
LangString MachineComponents ${LANG_SIMPCHINESE} "为所有人安装$\r$\n$\r$\n• 所有 Windows 账户均可使用的 BitNet 桌面程序及命令行工具$\r$\n• 必须安装：系统后台服务"
LangString PersonalComponents ${LANG_ENGLISH} "Only for me$\r$\n$\r$\n• BitNet desktop app and command-line tools for your Windows account$\r$\n• No system background service required"
LangString PersonalComponents ${LANG_SIMPCHINESE} "仅为自己安装$\r$\n$\r$\n• 当前 Windows 账户的 BitNet 桌面程序及命令行工具$\r$\n• 无需安装系统后台服务"
LangString UpgradeTitle ${LANG_ENGLISH} "Update BitNet"
LangString UpgradeTitle ${LANG_SIMPCHINESE} "升级 BitNet"
LangString RepairTitle ${LANG_ENGLISH} "Repair BitNet"
LangString RepairTitle ${LANG_SIMPCHINESE} "修复 BitNet"
LangString UpgradeSubtitle ${LANG_ENGLISH} "Review the installed version and the components that will be restarted."
LangString UpgradeSubtitle ${LANG_SIMPCHINESE} "确认当前版本及安装期间会重启的组件。"
LangString InstalledVersionText ${LANG_ENGLISH} "Installed version: $InstalledVersion"
LangString InstalledVersionText ${LANG_SIMPCHINESE} "当前安装版本：$InstalledVersion"
LangString BundleVersionText ${LANG_ENGLISH} "Installer version: ${VERSION}"
LangString BundleVersionText ${LANG_SIMPCHINESE} "安装包版本：${VERSION}"
LangString ConfirmInstall ${LANG_ENGLISH} "&Install"
LangString ConfirmInstall ${LANG_SIMPCHINESE} "安装(&I)"
LangString ConfirmUpgrade ${LANG_ENGLISH} "&Update"
LangString ConfirmUpgrade ${LANG_SIMPCHINESE} "升级(&U)"
LangString ConfirmRepair ${LANG_ENGLISH} "&Repair"
LangString ConfirmRepair ${LANG_SIMPCHINESE} "修复(&R)"
LangString RunningTitle ${LANG_ENGLISH} "BitNet is running"
LangString RunningTitle ${LANG_SIMPCHINESE} "BitNet 正在运行"
LangString RunningSubtitle ${LANG_ENGLISH} "Verified apps may be forced to close after a timeout. Reopen BitNet manually in other sessions."
LangString RunningSubtitle ${LANG_SIMPCHINESE} "已核实的进程超时后将强制关闭。其他会话需手动重新打开 BitNet。"
LangString CloseAndContinue ${LANG_ENGLISH} "Close and continue with administrator permissions"
LangString CloseAndContinue ${LANG_SIMPCHINESE} "关闭后继续（提升的权限）"
LangString FinishTitle ${LANG_ENGLISH} "BitNet setup finished"
LangString FinishTitle ${LANG_SIMPCHINESE} "BitNet 安装完成"
LangString FinishSubtitle ${LANG_ENGLISH} "Choose what to do when setup closes."
LangString FinishSubtitle ${LANG_SIMPCHINESE} "选择安装向导关闭时要执行的操作。"
LangString LaunchBitNet ${LANG_ENGLISH} "Open BitNet"
LangString LaunchBitNet ${LANG_SIMPCHINESE} "打开 BitNet 界面"
LangString StartService ${LANG_ENGLISH} "Start the background service"
LangString StartService ${LANG_SIMPCHINESE} "启动后台服务"
LangString Autostart ${LANG_ENGLISH} "Start automatically"
LangString Autostart ${LANG_SIMPCHINESE} "开机自启"
LangString DesktopLink ${LANG_ENGLISH} "Create a desktop shortcut"
LangString DesktopLink ${LANG_SIMPCHINESE} "添加桌面快捷方式"
LangString FinishLabel ${LANG_ENGLISH} "&Finish"
LangString FinishLabel ${LANG_SIMPCHINESE} "完成(&F)"
LangString FinishingLabel ${LANG_ENGLISH} "Finishing..."
LangString FinishingLabel ${LANG_SIMPCHINESE} "正在完成…"
LangString ModeRequired ${LANG_ENGLISH} "Specify /MODE=user or /MODE=service. Silent installation requires an explicit mode."
LangString ModeRequired ${LANG_SIMPCHINESE} "请指定 /MODE=user 或 /MODE=service。静默安装必须明确指定模式。"
LangString ModeMismatch ${LANG_ENGLISH} "The specified /MODE does not match the installed BitNet. Use /MODE=$InstallMode to update or repair this installation."
LangString ModeMismatch ${LANG_SIMPCHINESE} "指定的 /MODE 与当前 BitNet 的安装模式不同。请使用 /MODE=$InstallMode 升级或修复。"
LangString DialogFailed ${LANG_ENGLISH} "The installer could not display this page."
LangString DialogFailed ${LANG_SIMPCHINESE} "无法显示当前安装页面。"

!include "SetupCore.nsh"
!include "Remove.nsh"

Function .onInit
  StrCpy $LaunchApp 1
  StrCpy $LaunchService 1
  StrCpy $EnableAutostart 1
  StrCpy $DesktopShortcut 1
  StrCpy $ApprovedClose 0
  StrCpy $CoreExit 0

  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/uninstall" $1
  ${IfNot} ${Errors}
    ${If} $0 != "/uninstall"
    ${OrIf} ${Silent}
      SetErrorLevel 2
      Quit
    ${EndIf}
    Call RemoveBitNet
    Quit
  ${EndIf}
  ClearErrors
  ${GetOptions} $0 "/MODE=" $CommandLineMode
  ${If} ${Errors}
    StrCpy $CommandLineMode ""
  ${ElseIf} $CommandLineMode != "user"
  ${AndIf} $CommandLineMode != "service"
    SetErrorLevel 2
    MessageBox MB_OK|MB_ICONSTOP "$(ModeRequired)" /SD IDOK
    Abort
  ${EndIf}
  ${If} ${Silent}
  ${AndIf} $CommandLineMode == ""
    SetErrorLevel 2
    Abort
  ${EndIf}

  StrCpy $InstallMode $CommandLineMode
  ${If} $InstallMode == ""
    StrCpy $InstallMode "service"
  ${EndIf}
  Call CoreProbe
  ${If} $CoreError != ""
    Call SetCoreErrorLevel
    MessageBox MB_OK|MB_ICONSTOP "$CoreError" /SD IDOK
    Abort
  ${EndIf}
  ${If} $InstalledVersion != ""
  ${AndIf} $CommandLineMode != ""
  ${AndIf} $CommandLineMode != $InstallMode
    SetErrorLevel 2
    MessageBox MB_OK|MB_ICONSTOP "$(ModeMismatch)" /SD IDOK
    Abort
  ${EndIf}
FunctionEnd

Function ModePage
  ${If} $InstalledVersion != ""
    Abort
  ${EndIf}
  !insertmacro MUI_HEADER_TEXT "$(ModeTitle)" "$(ModeSubtitle)"
  Call CreateDialog

  ${NSD_CreateFirstRadioButton} 0 4u 100% 13u "$(AllUsers)"
  Pop $AllUsersRadio
  ${NSD_CreateLabel} 14u 19u 93% 26u "$(AllUsersDescription)"
  Pop $0
  ${NSD_CreateAdditionalRadioButton} 0 53u 100% 13u "$(Personal)"
  Pop $0
  ${If} $InstallMode == "user"
    ${NSD_Check} $0
  ${Else}
    ${NSD_Check} $AllUsersRadio
  ${EndIf}
  ${NSD_CreateLabel} 14u 68u 93% 26u "$(PersonalDescription)"
  Pop $0
  nsDialogs::Show
FunctionEnd

Function ModeLeave
  ${NSD_GetState} $AllUsersRadio $0
  ${If} $0 == ${BST_CHECKED}
    StrCpy $InstallMode "service"
  ${Else}
    StrCpy $InstallMode "user"
  ${EndIf}
FunctionEnd

Function ComponentsPage
  ${If} $InstalledVersion != ""
    Abort
  ${EndIf}
  !insertmacro MUI_HEADER_TEXT "$(ComponentsTitle)" "$(ComponentsSubtitle)"
  Call CreateDialog

  ${If} $InstallMode == "service"
    StrCpy $0 "$(MachineComponents)"
  ${Else}
    StrCpy $0 "$(PersonalComponents)"
  ${EndIf}
  ${NSD_CreateLabel} 0 4u 100% 60u "$0"
  Pop $0
  ${If} $RunningImages == ""
    GetDlgItem $0 $HWNDPARENT 1
    SendMessage $0 ${WM_SETTEXT} 0 "STR:$(ConfirmInstall)"
  ${EndIf}
  nsDialogs::Show
FunctionEnd

Function UpgradePage
  ${If} $InstalledVersion == ""
    Abort
  ${EndIf}
  ${If} $InstalledVersion == "${VERSION}"
    !insertmacro MUI_HEADER_TEXT "$(RepairTitle)" "$(UpgradeSubtitle)"
    StrCpy $1 "$(ConfirmRepair)"
  ${Else}
    !insertmacro MUI_HEADER_TEXT "$(UpgradeTitle)" "$(UpgradeSubtitle)"
    StrCpy $1 "$(ConfirmUpgrade)"
  ${EndIf}
  Call CreateDialog

  ${NSD_CreateLabel} 0 4u 100% 13u "$(InstalledVersionText)"
  Pop $0
  ${NSD_CreateLabel} 0 22u 100% 13u "$(BundleVersionText)"
  Pop $0
  ${NSD_CreateLabel} 0 45u 100% 64u "$UpgradeSummary"
  Pop $0
  ${If} $RunningImages == ""
    GetDlgItem $0 $HWNDPARENT 1
    SendMessage $0 ${WM_SETTEXT} 0 "STR:$1"
  ${EndIf}
  nsDialogs::Show
FunctionEnd

Function RunningPage
  ${If} $RunningImages == ""
    Abort
  ${EndIf}
  !insertmacro MUI_HEADER_TEXT "$(RunningTitle)" "$(RunningSubtitle)"
  Call CreateDialog

  StrCpy $ApprovedClose 0
  ${NSD_CreateMLText} 0 4u 100% 96u "$RunningImages"
  Pop $0
  ${NSD_Edit_SetReadOnly} $0 1
  ${NSD_CreateButton} 0 109u 100% 18u "$(CloseAndContinue)"
  Pop $0
  ${NSD_OnClick} $0 ApproveRunningClose
  GetDlgItem $0 $HWNDPARENT 1
  ShowWindow $0 ${SW_HIDE}
  nsDialogs::Show
FunctionEnd

Function ApproveRunningClose
  Pop $0
  StrCpy $ApprovedClose 1
  GetDlgItem $0 $HWNDPARENT 1
  ShowWindow $0 ${SW_SHOW}
  SendMessage $0 ${BM_CLICK} 0 0
FunctionEnd

Function RunningLeave
  ${If} $ApprovedClose == 0
    Abort
  ${EndIf}
FunctionEnd

Section
  ${If} ${Silent}
    StrCpy $LaunchApp 0
  ${EndIf}
  ${If} $InstalledVersion != ""
    StrCpy $LaunchApp 0
    StrCpy $LaunchService 0
    StrCpy $EnableAutostart 0
  ${ElseIf} $InstallMode == "user"
    StrCpy $LaunchService 0
  ${EndIf}
  ; Silent installs skip custom pages. Also recheck after process consent.
  Call CoreCheckInstaller
  Call CoreInstall
  ${If} $CoreError != ""
    Call SetCoreErrorLevel
    Abort "$CoreError"
  ${EndIf}
  ${If} ${Silent}
    Call CoreFinish
    ${If} $CoreError != ""
      Call SetCoreErrorLevel
      Abort "$CoreError"
    ${EndIf}
  ${EndIf}
SectionEnd

Function FinishPage
  !insertmacro MUI_HEADER_TEXT "$(FinishTitle)" "$(FinishSubtitle)"
  Call CreateDialog
  GetDlgItem $0 $HWNDPARENT 1
  SendMessage $0 ${WM_SETTEXT} 0 "STR:$(FinishLabel)"
  GetDlgItem $0 $HWNDPARENT 3
  EnableWindow $0 0

  StrCpy $1 4

  ${If} $InstalledVersion == ""
    ${NSD_CreateCheckbox} 0 "$1u" 100% 13u "$(LaunchBitNet)"
    Pop $LaunchAppCheck
    ${NSD_SetState} $LaunchAppCheck $LaunchApp
    IntOp $1 $1 + 18
    ${If} $InstallMode == "service"
      ${NSD_CreateCheckbox} 0 "$1u" 100% 13u "$(StartService)"
      Pop $LaunchServiceCheck
      ${NSD_SetState} $LaunchServiceCheck $LaunchService
      IntOp $1 $1 + 18
    ${EndIf}
    ${NSD_CreateCheckbox} 0 "$1u" 100% 13u "$(Autostart)"
    Pop $AutostartCheck
    ${NSD_SetState} $AutostartCheck $EnableAutostart
    IntOp $1 $1 + 18
  ${EndIf}
  ${NSD_CreateCheckbox} 0 "$1u" 100% 13u "$(DesktopLink)"
  Pop $ShortcutCheck
  ${NSD_SetState} $ShortcutCheck $DesktopShortcut
  ${If} $CoreWarning != ""
    IntOp $1 $1 + 21
    ${NSD_CreateLabel} 0 "$1u" 100% 64u "$CoreWarning"
    Pop $0
    SetCtlColors $0 0x905200 transparent
  ${EndIf}
  nsDialogs::Show
FunctionEnd

Function FinishLeave
  ${If} $InstalledVersion == ""
    ${NSD_GetState} $LaunchAppCheck $LaunchApp
    ${If} $InstallMode == "service"
      ${NSD_GetState} $LaunchServiceCheck $LaunchService
    ${EndIf}
    ${NSD_GetState} $AutostartCheck $EnableAutostart
  ${EndIf}
  ${NSD_GetState} $ShortcutCheck $DesktopShortcut

  EnableWindow $Dialog 0
  GetDlgItem $0 $HWNDPARENT 1
  SendMessage $0 ${WM_SETTEXT} 0 "STR:$(FinishingLabel)"
  EnableWindow $0 0
  Call CoreFinish
  ${If} $CoreError != ""
    EnableWindow $Dialog 1
    GetDlgItem $0 $HWNDPARENT 1
    SendMessage $0 ${WM_SETTEXT} 0 "STR:$(FinishLabel)"
    EnableWindow $0 1
    Call SetCoreErrorLevel
    MessageBox MB_OK|MB_ICONSTOP "$CoreError"
    Abort
  ${EndIf}
  SetErrorLevel 0
FunctionEnd

Function CreateDialog
  nsDialogs::Create 1018
  Pop $Dialog
  ${If} $Dialog == error
    SetErrorLevel 1
    MessageBox MB_OK|MB_ICONSTOP "$(DialogFailed)"
    Quit
  ${EndIf}
  GetDlgItem $0 $HWNDPARENT 1
  ShowWindow $0 ${SW_SHOW}
FunctionEnd

Function SetCoreErrorLevel
  ${If} $CoreExit == 0
    SetErrorLevel 1
  ${Else}
    SetErrorLevel $CoreExit
  ${EndIf}
FunctionEnd
