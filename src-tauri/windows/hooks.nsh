; An AI client may be running the MCP bridge from this folder. The update
; replaces it, so close only the copy installed here, not portable ones.
; The folder goes through the environment: an apostrophe in it would end a
; quoted PowerShell string, and brackets are wildcards to -like.
!macro NSIS_HOOK_PREINSTALL
  System::Call 'Kernel32::SetEnvironmentVariable(t "UTALK_INSTDIR", t "$INSTDIR\")'
  nsExec::Exec `powershell -NoProfile -NonInteractive -Command "Get-Process utalk-mcp -ErrorAction SilentlyContinue | Where-Object { $$_.Path -and $$_.Path.StartsWith($$env:UTALK_INSTDIR, [StringComparison]::OrdinalIgnoreCase) } | Stop-Process -Force"`
  Pop $0
!macroend
