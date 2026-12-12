@echo off
rem Windows wrapper around gather-logs.ps1: double-click, or run from cmd.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0gather-logs.ps1" %*
if errorlevel 1 pause
