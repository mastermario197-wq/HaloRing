@echo off
rem Builds the mod's Halo 2 data from your own Halo 2 maps (see README.txt).
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0setup.ps1"
if errorlevel 1 (
    echo.
    echo Setup did not finish. See the message above.
)
echo.
pause
