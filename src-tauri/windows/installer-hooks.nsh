; Match the Windows Chinese UI font and give Tauri's 8u maintenance radios
; enough height for full glyphs. Keep all original styles and other controls.
SetFont "Microsoft YaHei UI" 9
!include nsDialogs.nsh
!define InLineNativeCreateRadioButton "${NSD_CreateRadioButton}"
!undef NSD_CreateRadioButton
!define NSD_CreateRadioButton "!insertmacro InLineCreateRadioButton"
!macro InLineCreateRadioButton X Y WIDTH HEIGHT TEXT
  !if "${HEIGHT}" == "8u"
    ${InLineNativeCreateRadioButton} ${X} ${Y} ${WIDTH} 14u "${TEXT}"
  !else
    ${InLineNativeCreateRadioButton} ${X} ${Y} ${WIDTH} ${HEIGHT} "${TEXT}"
  !endif
!macroend

; Files are managed as one verified group by the custom Tauri template.
; Verified local interactive consent precedes cooperative exit.
Var InLineTransactionReady
Var InLineCreateStartMenu
Var InLineCreateDesktop
Var InLineRemoveShortcuts
Var InLineRegistryHive
Var InLineInteractiveMaintenance
Var InLineGuardReason
Var InLineGuardSummary
Var InLineGuardDetails
!define InLineGuardSource "${__FILEDIR__}"
!macro InLineExtractGuard
  InitPluginsDir
  File /oname=$PLUGINSDIR\InstallGuard.cs "${InLineGuardSource}\InstallGuard.cs"
  File /oname=$PLUGINSDIR\InstallMetadata.cs "${InLineGuardSource}\InstallMetadata.cs"
  File /oname=$PLUGINSDIR\install-guard.ps1 "${InLineGuardSource}\install-guard.ps1"
!macroend
!macro InLineGuard OPERATION
  StrCpy $InLineInteractiveMaintenance 0
  ${IfNot} ${Silent}
  ${AndIf} $PassiveMode != 1
    StrCpy $InLineInteractiveMaintenance 1
  ${EndIf}
  DetailPrint "正在检查目标程序和文件占用状态……"
  nsExec::ExecToStack '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\install-guard.ps1" -InstallDirectory "$INSTDIR" -Operation "${OPERATION}" -PayloadDirectory "$PLUGINSDIR\inline-payload" -ProductVersion "${VERSION}" -Publisher "${MANUFACTURER}" -BundleId "${BUNDLEID}" -DesktopDirectory "$DESKTOP" -ProgramsDirectory "$SMPROGRAMS" -StartMenuFolder ".$AppStartMenuFolder" -RegistryHive "$InLineRegistryHive" -CreateStartMenu $InLineCreateStartMenu -CreateDesktop $InLineCreateDesktop -RemoveShortcuts $InLineRemoveShortcuts -EstimatedSize ${ESTIMATEDSIZE} -InteractiveMaintenance $InLineInteractiveMaintenance'
  Pop $0
  Pop $1
  StrCpy $InLineGuardReason $1 2
  StrCpy $InLineGuardDetails $1 "" 3
  ${Switch} $InLineGuardReason
    ${Case} "00"
      StrCpy $InLineGuardSummary "程序文件与安装配置校验通过。"
      ${Break}
    ${Case} "10"
      StrCpy $InLineGuardSummary "旧版不支持自动安全退出。请正常退出 In Line，并从对应客户端断开 In Line MCP 后重试。"
      ${Break}
    ${Case} "11"
      StrCpy $InLineGuardSummary "仍有目标程序运行。请使用交互式安装或卸载，确认安全退出。"
      ${Break}
    ${Case} "12"
      StrCpy $InLineGuardSummary "无法确认全部占用者属于本次安装。请核对占用程序和所属用户。"
      ${Break}
    ${Case} "13"
      StrCpy $InLineGuardSummary "目标程序未接受安全退出。请检查是否还有编辑中的表单或未完成的任务。"
      ${Break}
    ${Case} "14"
      StrCpy $InLineGuardSummary "已取消安全退出，本次未替换程序文件。"
      ${Break}
    ${Case} "15"
      StrCpy $InLineGuardSummary "有任务尚未安全完成或目标程序仍在运行，本次未替换程序文件。"
      ${Break}
    ${Case} "16"
      StrCpy $InLineGuardSummary "没有足够权限读取或更新目标文件。请检查安装目录权限。"
      ${Break}
    ${Case} "17"
      StrCpy $InLineGuardSummary "安装事务未通过校验。请保留恢复资料并按日志核对。"
      ${Break}
    ${Case} "18"
      StrCpy $InLineGuardSummary "恢复尚未核验完成。请保留恢复资料，暂停使用此安装目录。"
      ${Break}
    ${Case} "21"
      StrCpy $InLineGuardSummary "目标文件仍被占用，无法取得安装所需的独占访问。"
      ${Break}
    ${Default}
      StrCpy $InLineGuardSummary "无法确认文件组安全可用，安装或卸载已停止。"
  ${EndSwitch}
  DetailPrint "$InLineGuardSummary"
  ${If} $0 != 0
    DetailPrint "$InLineGuardDetails"
  ${EndIf}
!macroend
!macro InLineRequireGuard OPERATION
  !if "${OPERATION}" == "install"
    inline_install_guard_retry:
  !endif
  !insertmacro InLineGuard "${OPERATION}"
  ${If} $0 != 0
    !if "${OPERATION}" == "install"
      ${If} $0 == 1
      ${AndIf} $InLineInteractiveMaintenance == 1
        ${Switch} $InLineGuardReason
          ${Case} "10"
          ${Case} "12"
          ${Case} "13"
          ${Case} "15"
          ${Case} "16"
          ${Case} "21"
            MessageBox MB_ICONEXCLAMATION|MB_RETRYCANCEL|MB_DEFBUTTON2 "$InLineGuardSummary$\r$\n$InLineGuardDetails$\r$\n$\r$\n如 In Line 仍驻留在系统托盘，请从托盘菜单选择“退出”。如旧版 MCP 仍占用，请在对应客户端正常断开连接。解除占用或修正访问权限后，点击“重试”继续安装。" IDRETRY inline_install_guard_retry
            SetErrorLevel 1
            Abort
        ${EndSwitch}
      ${EndIf}
    !endif
    SetErrorLevel 1
    IfSilent +2
    MessageBox MB_ICONSTOP "$InLineGuardSummary$\r$\n$InLineGuardDetails$\r$\n诊断日志位于当前用户的临时目录。"
    Abort
  ${EndIf}
!macroend
!macro NSIS_HOOK_PREINSTALL
  !if "${INSTALLMODE}" != "currentUser"
    !error "Review In-Line metadata scope before changing the currentUser install mode."
  !endif
  !if "${ARCH}" != "x64"
    !error "Review In-Line metadata registry view before changing the x64 target."
  !endif
  StrCpy $InLineRegistryHive "CurrentUser"
  StrCpy $InLineCreateStartMenu 1
  StrCpy $InLineCreateDesktop 0
  StrCpy $InLineRemoveShortcuts 1
  ${If} $PassiveMode = 1
  ${OrIf} ${Silent}
    StrCpy $InLineCreateDesktop 1
  ${EndIf}
  ${If} $WixMode = 0
    ${If} $UpdateMode = 1
    ${OrIf} $NoShortcutMode = 1
      StrCpy $InLineCreateStartMenu 0
      StrCpy $InLineCreateDesktop 0
    ${EndIf}
  ${EndIf}
  !insertmacro InLineExtractGuard
!macroend
!macro NSIS_HOOK_POSTINSTALL
  !insertmacro InLineRequireGuard "finalize"
  StrCpy $InLineTransactionReady 0
!macroend
!macro NSIS_HOOK_PREUNINSTALL
  StrCpy $InLineRegistryHive "CurrentUser"
  StrCpy $InLineCreateStartMenu 0
  StrCpy $InLineCreateDesktop 0
  StrCpy $InLineRemoveShortcuts 1
  !insertmacro MUI_STARTMENU_GETFOLDER Application $AppStartMenuFolder
  ${If} $UpdateMode = 1
    StrCpy $InLineRemoveShortcuts 0
  ${EndIf}
  !insertmacro InLineExtractGuard
  !insertmacro InLineRequireGuard "uninstall"
  StrCpy $InLineTransactionReady 1
!macroend
!macro NSIS_HOOK_POSTUNINSTALL
  !insertmacro InLineRequireGuard "finalize"
  StrCpy $InLineTransactionReady 0
  RMDir "$INSTDIR" ; empty directories only; unknown/user files are preserved
!macroend
