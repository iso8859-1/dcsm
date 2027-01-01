; Puts the templates that come with the editor into the personal library.
; A file that is already there stays: the user may have changed it.
; Uninstalling leaves the library alone.
!define DCSM_TEMPLATES "${__FILEDIR__}\..\..\templates"

!macro NSIS_HOOK_POSTINSTALL
  SetOutPath "$LOCALAPPDATA\dcsm\templates"
  SetOverwrite off
  File "${DCSM_TEMPLATES}\*.lua"
  SetOverwrite on
  SetOutPath $INSTDIR
!macroend
