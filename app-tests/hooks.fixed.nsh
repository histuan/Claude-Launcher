; What the installer does besides Tauri's own steps.
!define OLD_NAME "Multi-Account Launcher for Claude"
!define OLD_KEY "Software\2a59b0c9-6058-5ac0-a55c-0e1b53437313"

Var HadDesktopShortcut

; The box that makes a desktop shortcut starts unticked.
!macro NSIS_HOOK_PREFINISHPAGE
  !define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED
!macroend

; $R0 = the folder of 1.0.x, or "". Its uninstaller deletes the whole folder, so it has to look like one, and the new
; version cannot be in it.
!macro FIND_OLD
  ReadRegStr $R0 HKCU "${OLD_KEY}" "InstallLocation"
  StrCpy $R1 $R0 1 -1
  ${If} $R1 == "\"
    StrCpy $R0 $R0 -1
  ${EndIf}
  StrLen $R1 "$R0\"
  StrCpy $R1 "$INSTDIR\" $R1
  ${If} $R0 == ""
  ${OrIf} $R1 == "$R0\"
  ${OrIfNot} ${FileExists} "$R0\${OLD_NAME}.exe"
  ${OrIfNot} ${FileExists} "$R0\resources\app.asar"
  ${OrIfNot} ${FileExists} "$R0\Uninstall ${OLD_NAME}.exe"
    StrCpy $R0 ""
  ${EndIf}
!macroend

; An update starts the installer while the launcher is still closing. Ending a program that is already on its way out can
; fail, and a silent install then stops without a word: nothing open and nothing updated.
!macro WAIT_TO_CLOSE EXE
  ${If} ${Silent}
  ${OrIf} $PassiveMode = 1
    ${For} $R3 1 20
      nsis_tauri_utils::FindProcessCurrentUser "${EXE}"
      Pop $R4
      ${If} $R4 <> 0
        ${ExitFor}
      ${EndIf}
      Sleep 500
    ${Next}
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro WAIT_TO_CLOSE "${OLD_NAME}.exe"
  !insertmacro WAIT_TO_CLOSE "${MAINBINARYNAME}.exe"
  ${If} ${FileExists} "$DESKTOP\${PRODUCTNAME}.lnk"
    StrCpy $HadDesktopShortcut 1
  ${EndIf}
  ; Asks before closing it: a sign-in may be half way.
  !insertmacro FIND_OLD
  ${If} $R0 != ""
    !insertmacro CheckIfAppIsRunning "$R0\${OLD_NAME}.exe" "${OLD_NAME}"
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; To Windows, 1.0.x is another program. It goes only now, with the new one already in place. Its uninstaller never
  ; touches the cards or the profile folders.
  !insertmacro FIND_OLD
  ${If} $R0 != ""
    ; `_?=` makes it run from its own folder, so that ExecWait waits for it. It then cannot delete itself.
    ExecWait '"$R0\Uninstall ${OLD_NAME}.exe" /S /KEEP_APP_DATA /currentuser _?=$R0' $R2
    ${If} $R2 = 0
    ${AndIfNot} ${FileExists} "$R0\${OLD_NAME}.exe"
      Delete "$R0\Uninstall ${OLD_NAME}.exe"
      RMDir "$R0"
      ; Only installers it downloaded, about 90 MB each. The running one, if it came from there, stays.
      RMDir /r "$LOCALAPPDATA\claude-launcher-updater"
    ${EndIf}
  ${EndIf}

  ; Tauri's silent installs make a desktop shortcut without asking.
  ${If} ${Silent}
  ${OrIf} $PassiveMode = 1
    ${If} $HadDesktopShortcut <> 1
      Delete "$DESKTOP\${PRODUCTNAME}.lnk"
    ${EndIf}
  ${EndIf}

  ; Called by the update of 1.0.x, with its own flags (/S --updated --force-run): open the new version.
  ${GetOptions} $InstallerArgs "--force-run" $R1
  ${IfNot} ${Errors}
    nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" "--updated"
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; WebView2's own cache. The cards, the photos and the settings are in another folder and stay.
  ${If} $UpdateMode <> 1
    RMDir /r "$LOCALAPPDATA\${BUNDLEID}"
  ${EndIf}
!macroend
