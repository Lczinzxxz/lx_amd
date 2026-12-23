@echo off
setlocal
set "LX_AMD_SHELL=%ProgramFiles%\PowerShell\7\pwsh.exe"
if not exist "%LX_AMD_SHELL%" set "LX_AMD_SHELL=%USERPROFILE%\.cache\codex-runtimes\codex-primary-runtime\dependencies\native\powershell\pwsh.exe"
if not exist "%LX_AMD_SHELL%" (
    where.exe /Q pwsh.exe
    if errorlevel 1 (
        echo O menu do lx_amd precisa do PowerShell 7.
        pause
        exit /b 1
    )
    set "LX_AMD_SHELL=pwsh.exe"
)
start "" "%LX_AMD_SHELL%" -NoLogo -NoProfile -STA -WindowStyle Hidden -File "%~dp0launcher\lx_amd.ps1" %*
