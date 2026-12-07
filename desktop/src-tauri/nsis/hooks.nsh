; PrismLab NSIS installer hooks (bundle > windows > nsis > installerHooks).
;
; Windows Explorer caches a shortcut icon by its target path. An upgrade keeps
; the existing desktop and start menu shortcuts pointing at the same executable,
; so the shell can keep painting the previous version's icon until its cache is
; rebuilt. Broadcasting SHCNE_ASSOCCHANGED after the payload has been written
; makes the shell drop that cache and re-read the icon of every shortcut and
; menu entry that resolves to the freshly installed executable.
;
; Tauri's installer.nsi inserts these macros, when defined, at these points:
;   NSIS_HOOK_POSTINSTALL   - payload copied, registry written, shortcuts created
;   NSIS_HOOK_POSTUNINSTALL - files, registry keys and shortcuts already removed

!macro NSIS_HOOK_POSTINSTALL
  ; SHCNE_ASSOCCHANGED = 0x08000000, SHCNF_IDLIST | SHCNF_FLUSH = 0x1000.
  DetailPrint "Refreshing the Windows shell icon cache"
  System::Call 'Shell32::SHChangeNotify(i 0x8000000, i 0x1000, i 0, i 0)'
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; The shortcuts are gone by now; let the shell forget their cached icons.
  DetailPrint "Refreshing the Windows shell icon cache"
  System::Call 'Shell32::SHChangeNotify(i 0x8000000, i 0x1000, i 0, i 0)'
!macroend
