@echo off
setlocal
rem Every Site of Grace is unlocked on this character (not the Ashen Capital's): warp from the map.
rem Run from the HaloRing folder, the request goes to its settings folder (any Halo Ring version).
rem Run from anywhere else (even inside the zip), it goes to %PUBLIC%\HaloRing, where Halo Ring 2.4
rem or newer also looks while you're in the world.
set "MOD=%~dp0..\"
if exist "%MOD%halomod_rs.dll" if exist "%MOD%settings\" (set "HR=%MOD%settings") else (set "HR=%PUBLIC%\HaloRing")
if not defined HR set "HR=%PUBLIC%\HaloRing"
if not exist "%HR%" mkdir "%HR%"
set "REQ=%HR%\halomod_laddertest.txt"
>"%REQ%" echo graces
echo Every Site of Grace is unlocked on this character (not the Ashen Capital's): warp from the map.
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
echo Done: the game took it (a message shows in the game).
timeout /t 4 >nul
