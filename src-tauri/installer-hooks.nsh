; What the installer does besides Tauri's own steps.
!define OLD_NAME "Multi-Account Launcher for Claude"
!define OLD_KEY "Software\2a59b0c9-6058-5ac0-a55c-0e1b53437313"

!macro NSIS_HOOK_POSTINSTALL
  ; To Windows, 1.0.x is another program. It goes only now, with the new one already in place. Its uninstaller never
  ; touches the cards or the profile folders.
  ReadRegStr $R0 HKCU "${OLD_KEY}" "InstallLocation"
  ${If} $R0 != ""
  ${AndIf} ${FileExists} "$R0\Uninstall ${OLD_NAME}.exe"
    ; `_?=` makes it run from its own folder, so that ExecWait waits for it. It then cannot delete itself.
    ExecWait '"$R0\Uninstall ${OLD_NAME}.exe" /S /KEEP_APP_DATA /currentuser _?=$R0'
    ${IfNot} ${FileExists} "$R0\${OLD_NAME}.exe"
      Delete "$R0\Uninstall ${OLD_NAME}.exe"
      RMDir "$R0"
      ; Only installers it downloaded, about 90 MB each. The running one, if it came from there, stays.
      RMDir /r "$LOCALAPPDATA\claude-launcher-updater"
    ${EndIf}
  ${EndIf}

  ; Called by the update of 1.0.x, with its own flags (/S --updated --force-run): open the new version, and do not leave
  ; the desktop shortcut that silent installs create, which 1.0.x never had.
  ${GetOptions} $InstallerArgs "--force-run" $R1
  ${IfNot} ${Errors}
    Delete "$DESKTOP\${PRODUCTNAME}.lnk"
    nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" "--updated"
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; WebView2's own cache. The cards, the photos and the settings are in another folder and stay.
  ${If} $UpdateMode <> 1
    RMDir /r "$LOCALAPPDATA\${BUNDLEID}"
  ${EndIf}
!macroend
