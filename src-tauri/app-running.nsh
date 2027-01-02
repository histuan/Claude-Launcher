; Takes the place of Tauri's check for an open launcher. Tauri's ends whatever has the file open, and that can be a Windows
; service that is only looking at the program. The service cannot be ended, so the update stops without a word and leaves the
; launcher closed; as administrator it can, and Windows loses it (tauri-apps/tauri#16809). This one only knows the program itself.
!macro CheckIfAppIsRunning PATH NAME
  ${GetFileName} "${PATH}" $R3
  nsis_tauri_utils::FindProcessCurrentUser "$R3"
  Pop $R4

  ${If} $R4 = 0
    ${If} ${Silent}
    ${OrIf} $PassiveMode = 1
      ; An update starts while the launcher is still closing: up to 10 seconds to finish by itself.
      ${For} $R5 1 20
        Sleep 500
        nsis_tauri_utils::FindProcessCurrentUser "$R3"
        Pop $R4
        ${If} $R4 <> 0
          ${ExitFor}
        ${EndIf}
      ${Next}
    ${Else}
      nsis_tauri_utils::StrReplace "$(appRunningOkKill)" "{{product_name}}" "${NAME}"
      Pop $R5
      ${If} ${Cmd} `MessageBox MB_OKCANCEL "$R5" IDCANCEL`
        Abort
      ${EndIf}
    ${EndIf}

    ${If} $R4 = 0
      nsis_tauri_utils::KillProcessCurrentUser "$R3"
      Pop $R4
    ${EndIf}
    ; Windows lets go of the files a moment after the process ends.
    Sleep 500
    nsis_tauri_utils::FindProcessCurrentUser "$R3"
    Pop $R4
    ${If} $R4 = 0
      nsis_tauri_utils::StrReplace "$(failedToKillApp)" "{{product_name}}" "${NAME}"
      Pop $R5
      Abort "$R5"
    ${EndIf}
  ${EndIf}
!macroend
