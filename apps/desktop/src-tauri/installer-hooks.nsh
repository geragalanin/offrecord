; Hooks of the Windows installer (tauri.ffmpeg.conf.json).
;
; ffmpeg can go on for a while after Offrecord quits for an update: it
; finishes the file it is writing. Windows doesn't let anyone overwrite a
; program that runs, and the installer would stop to ask about it, but it can
; be renamed. What still runs is deleted by the next install or uninstall.
!macro MOVE_ASIDE NAME
  Delete "$INSTDIR\${NAME}.old"
  Rename "$INSTDIR\${NAME}" "$INSTDIR\${NAME}.old"
  Delete "$INSTDIR\${NAME}.old"
!macroend

!macro NSIS_HOOK_PREINSTALL
  ; The installer does this too, but only after this hook. Whoever cancels
  ; here because Offrecord is running keeps an app with its ffmpeg.
  !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  !insertmacro MOVE_ASIDE "ffmpeg.exe"
  !insertmacro MOVE_ASIDE "ffprobe.exe"
  ClearErrors
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  Delete "$INSTDIR\ffmpeg.exe.old"
  Delete "$INSTDIR\ffprobe.exe.old"
  ClearErrors
!macroend
