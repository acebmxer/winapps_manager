@echo off
rem WinApps-Manager: Windows runs this once, at the end of its own setup.
rem The folder it sits in was copied to C:\OEM. Everything is done by setup.ps1;
rem this file only starts it and keeps a log.
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%~dp0setup.ps1" > "%~dp0setup.log" 2>&1
exit /b 0
