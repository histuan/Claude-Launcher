; Takes the place of Tauri's check for an open launcher. Tauri's ends whatever has the file open, and that can be a Windows
; service that is only looking at the program. The service cannot be ended, so a silent update stops without a word and leaves
; the launcher closed (tauri-apps/tauri#16809).

; Sets $R4: 0 = the file can be written; 1 = this launcher is open; 2 = only something else has the file, such as that service.
; A launcher of another Windows user or folder does not hold this file, so it is 0.
!macro IS_OPEN PATH NAME
  StrCpy $R4 0
  ${If} ${FileExists} "${PATH}"
    ClearErrors
    FileOpen $R6 "${PATH}" a ; changes nothing in it
    ${If} ${Errors}
      nsis_tauri_utils::FindProcess "${NAME}"
      Pop $R4
      ${If} $R4 = 0
        StrCpy $R4 1
      ${Else}
        StrCpy $R4 2
      ${EndIf}
    ${Else}
      FileClose $R6
    ${EndIf}
  ${EndIf}
!macroend

!macro CheckIfAppIsRunning PATH NAME
  ${GetFileName} "${PATH}" $R3
  !insertmacro IS_OPEN "${PATH}" "$R3"

  ${If} $R4 = 1
  ${AndIfNot} ${Silent}
  ${AndIf} $PassiveMode <> 1
    nsis_tauri_utils::StrReplace "$(appRunningOkKill)" "{{product_name}}" "${NAME}"
    Pop $R5
    ${If} ${Cmd} `MessageBox MB_OKCANCEL "$R5" IDCANCEL`
      nsis_tauri_utils::StrReplace "$(appRunning)" "{{product_name}}" "${NAME}"
      Pop $R5
      Abort "$R5"
    ${EndIf}
  ${ElseIf} $R4 <> 0
    ; An update starts while the launcher is still closing: up to 10 seconds to finish by itself.
    ${For} $R5 1 20
      Sleep 500
      !insertmacro IS_OPEN "${PATH}" "$R3"
      ${If} $R4 = 0
        ${ExitFor}
      ${EndIf}
    ${Next}
  ${EndIf}

  ; Windows lets go of the file a moment after the process ends: up to 5 seconds.
  ${If} $R4 = 1
    ${For} $R5 1 10
      nsis_tauri_utils::KillProcessCurrentUser "$R3"
      Pop $R6
      Sleep 500
      !insertmacro IS_OPEN "${PATH}" "$R3"
      ${If} $R4 = 0
        ${ExitFor}
      ${EndIf}
    ${Next}
  ${EndIf}
  ; Open as administrator, for example. Nothing was changed yet.
  ${If} $R4 = 1
    nsis_tauri_utils::StrReplace "$(failedToKillApp)" "{{product_name}}" "${NAME}"
    Pop $R5
    Abort "$R5"
  ${EndIf}
!macroend
