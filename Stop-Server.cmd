@echo off
cd /d "%~dp0"
powershell.exe -NoProfile -Command "Get-Process -Name VoxWheelServer -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq (Join-Path (Get-Location) 'VoxWheelServer.exe') } | Stop-Process"
