@echo off
setlocal
powershell.exe -NoProfile -ExecutionPolicy RemoteSigned -File "%~dp0package-windows.ps1"
set "result=%ERRORLEVEL%"
if not "%result%"=="0" echo Packaging failed with exit code %result%.
exit /b %result%
