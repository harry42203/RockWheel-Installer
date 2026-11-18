; The Last.fm helper, rw-lastfm-agent.exe, runs apart from RockWheel.exe:
; the setup closes it (asking first, as for RockWheel itself) before its
; file is replaced or removed.
;
; Its start at login (the user's Run value "RockWheel Last.fm") is left as
; it is on an uninstall. A manual upgrade runs the old uninstaller without
; /UPDATE (Tauri's reinstall page uninstalls first by default), so removing
; it there would turn the person's choice off at every upgrade, from an
; uninstaller a later version can't change. A value whose program is gone
; starts nothing.

!macro NSIS_HOOK_PREINSTALL
  !insertmacro CheckIfAppIsRunning "$INSTDIR\rw-lastfm-agent.exe" "RockWheel Last.fm"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro CheckIfAppIsRunning "$INSTDIR\rw-lastfm-agent.exe" "RockWheel Last.fm"
!macroend
