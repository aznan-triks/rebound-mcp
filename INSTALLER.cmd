@echo off
chcp 65001 >nul
title rebound-mcp - Setup / Installation
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0installer\installer.ps1" %*
