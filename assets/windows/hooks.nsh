; Added to the setup's script (tauri.windows.conf.json).

; The tests point this elsewhere.
!ifndef XTERMIUM_CLASSES
  !define XTERMIUM_CLASSES "Software\Classes"
!endif

; "Open in xtermium" on a folder's menu (src/explorer.rs writes it), taken away if it runs
; the copy being removed: a portable or Scoop copy's entry stays.
!macro XTERMIUM_FORGET_MENU KEY
  ReadRegStr $0 HKCU "${XTERMIUM_CLASSES}\${KEY}\command" ""
  StrCpy $1 '"$INSTDIR\'
  StrLen $2 $1
  StrCpy $0 $0 $2
  ${If} $0 == $1
    DeleteRegKey HKCU "${XTERMIUM_CLASSES}\${KEY}"
  ${EndIf}
!macroend

; An update uninstalls too, and keeps the entry. So does a setup run by hand over an install: it starts the
; uninstaller where it is, while one started by the person copies itself elsewhere first.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
  ${AndIf} $EXEDIR != $INSTDIR
    !insertmacro XTERMIUM_FORGET_MENU "Directory\Background\shell\xtermium"
    !insertmacro XTERMIUM_FORGET_MENU "Directory\shell\xtermium"
    !insertmacro XTERMIUM_FORGET_MENU "Drive\shell\xtermium"
  ${EndIf}
!macroend
