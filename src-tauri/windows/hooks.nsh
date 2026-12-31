; An AI client may be running the MCP bridge from this folder. The update
; replaces it, so close only the copy installed here, not portable ones.
!macro NSIS_HOOK_PREINSTALL
  nsExec::Exec `powershell -NoProfile -NonInteractive -Command "Get-Process utalk-mcp -ErrorAction SilentlyContinue | Where-Object { $$_.Path -like '$INSTDIR\*' } | Stop-Process -Force"`
  Pop $0
!macroend
