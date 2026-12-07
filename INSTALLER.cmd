@echo off
setlocal
chcp 65001 >nul
title rebound-mcp - Setup / Installation
set "PS_EXE=powershell.exe"
where powershell.exe >nul 2>&1 || set "PS_EXE=%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe"
if not exist "%PS_EXE%" (
  where powershell.exe >nul 2>&1 || (
    echo [ERROR] Windows PowerShell ^(powershell.exe^) not found on this machine.
    pause
    exit /b 1
  )
)
"%PS_EXE%" -NoProfile -ExecutionPolicy Bypass -File "%~dp0installer\installer.ps1" %*
set "RC=%ERRORLEVEL%"
if not "%RC%"=="0" (
  echo.
  echo Installer exited with code %RC%.
)
exit /b %RC%
