@echo off
setlocal
title Larp - Optional: Lock Pages in Memory privilege (Run as Administrator)

net session >nul 2>&1
if errorlevel 1 (
    echo ====================================================================
    echo  ERROR: Please right-click this file and choose:
    echo         "Run as administrator"
    echo ====================================================================
    echo.
    pause
    exit /b 1
)

echo ====================================================================
echo  OPTIONAL: Grant "Lock Pages in Memory" privilege to the current user
echo ====================================================================
echo.
echo  This privilege lets a process keep its pages resident in physical
echo  RAM instead of being paged out to disk. Larp uses it on native
echo  Windows to hold the title's memory pager pool (the pages the game
echo  streams textures, geometry and audio into) in RAM, so the game
echo  does not stall on a page fault when an asset is first touched.
echo.
echo  Effect: fewer micro-stutters during streaming, steadier frame times.
echo  Side effect: the pages the title pins are not available to other
echo  apps while Larp runs. Close other heavy apps first.
echo.
echo  After this script runs you must LOG OFF and LOG BACK IN (or reboot)
echo  for Windows to pick up the new privilege.
echo.
echo    [1] Grant the privilege to the current user
echo    [2] Revoke the privilege from the current user
echo    [3] Show who has it right now
echo    [4] Cancel
echo.
choice /c 1234 /n /m "Press 1, 2, 3 or 4: "
if errorlevel 4 exit /b 0
if errorlevel 3 goto SHOW
if errorlevel 2 goto REVOKE
goto GRANT

:GRANT
powershell -NoProfile -ExecutionPolicy Bypass -Command "$ErrorActionPreference='Stop'; $u=[Environment]::UserName; $d=[Environment]::UserDomainName; $acct='{0}\{1}' -f $d,$u; $sid=([Security.Principal.NTAccount]$acct).Translate([Security.Principal.SecurityIdentifier]).Value; $tmp=Join-Path $env:TEMP 'lx_amd-seclock'; New-Item -ItemType Directory -Force -Path $tmp | Out-Null; $exp=Join-Path $tmp 'current.inf'; $imp=Join-Path $tmp 'patched.inf'; $db=Join-Path $tmp 'patched.sdb'; secedit /export /cfg $exp /areas USER_RIGHTS | Out-Null; $lines=Get-Content -LiteralPath $exp; $found=$false; $out=@(); foreach($l in $lines){ if($l -match '^SeLockMemoryPrivilege\s*='){ $found=$true; $rhs=$l -replace '^SeLockMemoryPrivilege\s*=\s*',''; $members=@(); foreach($m in ($rhs -split ',')){ $m=$m.Trim(); if($m -ne ''){ if($m -notmatch '^\*'){ try{ $s=([Security.Principal.NTAccount]$m).Translate([Security.Principal.SecurityIdentifier]).Value; $members += ('*' + $s) }catch{ $members += $m } } else { $members += $m } } }; if(($members -notcontains ('*' + $sid))){ $members += ('*' + $sid) }; $out += ('SeLockMemoryPrivilege = ' + ($members -join ',')) } else { $out += $l } }; if(-not $found){ $out += ('SeLockMemoryPrivilege = *' + $sid) }; Set-Content -LiteralPath $imp -Value $out -Encoding Unicode; secedit /configure /db $db /cfg $imp /areas USER_RIGHTS /quiet; if($LASTEXITCODE -ne 0){ throw ('secedit failed with exit code ' + $LASTEXITCODE) }; Write-Host ('Granted SeLockMemoryPrivilege to ' + $acct) -ForegroundColor Green; Write-Host 'LOG OFF and LOG BACK IN for Windows to apply the change.' -ForegroundColor Yellow"
if errorlevel 1 (
    echo.
    echo Grant FAILED. Inspect the PowerShell output above.
) else (
    echo.
    echo DONE. Log off and log back in now.
)
echo.
pause
exit /b 0

:REVOKE
powershell -NoProfile -ExecutionPolicy Bypass -Command "$ErrorActionPreference='Stop'; $u=[Environment]::UserName; $d=[Environment]::UserDomainName; $acct='{0}\{1}' -f $d,$u; $sid=([Security.Principal.NTAccount]$acct).Translate([Security.Principal.SecurityIdentifier]).Value; $tmp=Join-Path $env:TEMP 'lx_amd-seclock'; New-Item -ItemType Directory -Force -Path $tmp | Out-Null; $exp=Join-Path $tmp 'current.inf'; $imp=Join-Path $tmp 'patched.inf'; $db=Join-Path $tmp 'patched.sdb'; secedit /export /cfg $exp /areas USER_RIGHTS | Out-Null; $lines=Get-Content -LiteralPath $exp; $out=@(); foreach($l in $lines){ if($l -match '^SeLockMemoryPrivilege\s*='){ $rhs=$l -replace '^SeLockMemoryPrivilege\s*=\s*',''; $members=@(); foreach($m in ($rhs -split ',')){ $m=$m.Trim(); if($m -ne ''){ $resolved=$m; if($m -match '^\*'){ $resolved=$m } else { try{ $s=([Security.Principal.NTAccount]$m).Translate([Security.Principal.SecurityIdentifier]).Value; $resolved=('*' + $s) }catch{} }; if($resolved -ne ('*' + $sid)){ $members += $resolved } } }; if($members.Count -gt 0){ $out += ('SeLockMemoryPrivilege = ' + ($members -join ',')) } } else { $out += $l } }; Set-Content -LiteralPath $imp -Value $out -Encoding Unicode; secedit /configure /db $db /cfg $imp /areas USER_RIGHTS /quiet; if($LASTEXITCODE -ne 0){ throw ('secedit failed with exit code ' + $LASTEXITCODE) }; Write-Host ('Revoked SeLockMemoryPrivilege from ' + $acct) -ForegroundColor Green; Write-Host 'LOG OFF and LOG BACK IN for Windows to apply the change.' -ForegroundColor Yellow"
if errorlevel 1 (
    echo.
    echo Revoke FAILED. Inspect the PowerShell output above.
) else (
    echo.
    echo DONE. Log off and log back in now.
)
echo.
pause
exit /b 0

:SHOW
powershell -NoProfile -ExecutionPolicy Bypass -Command "$tmp=Join-Path $env:TEMP 'lx_amd-seclock-show'; New-Item -ItemType Directory -Force -Path $tmp | Out-Null; $exp=Join-Path $tmp 'current.inf'; secedit /export /cfg $exp /areas USER_RIGHTS | Out-Null; $line=(Get-Content -LiteralPath $exp | Where-Object { $_ -match '^SeLockMemoryPrivilege\s*=' }); if($null -eq $line){ Write-Host 'No account currently has SeLockMemoryPrivilege.' -ForegroundColor Yellow; return }; Write-Host ('Raw policy line: ' + $line) -ForegroundColor Cyan; $rhs=$line -replace '^SeLockMemoryPrivilege\s*=\s*',''; foreach($m in ($rhs -split ',')){ $m=$m.Trim(); if($m -eq '') { continue }; if($m -match '^\*'){ try{ $acct=([Security.Principal.SecurityIdentifier]($m.TrimStart('*'))).Translate([Security.Principal.NTAccount]).Value; Write-Host ('  ' + $acct + '   (' + $m + ')') }catch{ Write-Host ('  ' + $m + '   (unresolved SID)') } } else { Write-Host ('  ' + $m) } }"
echo.
pause
exit /b 0
