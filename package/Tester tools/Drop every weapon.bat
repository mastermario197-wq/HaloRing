@echo off
setlocal
rem Every Halo gun is laid out on the ground ahead of you, then the throwables behind you: the Halo 3
rem equipment (Bubble Shield, Trip Mine, ...) with frag and plasma grenades (Halo Ring 3.0 or newer).
rem Run from the HaloRing folder, the request goes to its settings folder (any Halo Ring version).
rem Run from anywhere else (even inside the zip), it goes to %PUBLIC%\HaloRing, where Halo Ring 2.4
rem or newer also looks while you're in the world.
set "MOD=%~dp0..\"
if exist "%MOD%halomod_rs.dll" if exist "%MOD%settings\" (set "HR=%MOD%settings") else (set "HR=%PUBLIC%\HaloRing")
if not defined HR set "HR=%PUBLIC%\HaloRing"
if not exist "%HR%" mkdir "%HR%"
set "REQ=%HR%\halomod_droptest.txt"
>"%REQ%" echo all
echo Every Halo gun is laid out on the ground ahead of you.
echo Waiting for the game to take it...
for /l %%i in (1,1,10) do (
  if not exist "%REQ%" goto done
  timeout /t 1 /nobreak >nul
)
del "%REQ%" >nul 2>&1
echo.
echo NOTHING HAPPENED: the game didn't pick this up. Check that:
echo  - Elden Ring is running with Halo Ring (started from HaloRing's haloring.me3),
echo  - you are in the world: not at the title screen, loading, or in a menu,
echo  - this tool is in the HaloRing folder you play from (or that Halo Ring is 2.4 or newer).
echo (The request was written to %REQ%)
echo.
pause
exit /b 1
:done
echo Done: the guns are ahead of you.
rem The game takes one request at a time: now the throwables, behind you.
>"%REQ%" echo equip:all
for /l %%i in (1,1,10) do (
  if not exist "%REQ%" goto done2
  timeout /t 1 /nobreak >nul
)
del "%REQ%" >nul 2>&1
echo The throwables weren't laid out (Halo Ring older than 3.0, or the game stopped taking requests).
timeout /t 6 >nul
exit /b 0
:done2
echo Done: the throwables are behind you (turn around).
timeout /t 4 >nul
