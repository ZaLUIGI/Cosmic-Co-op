@echo off
cd /d "%~dp0"
echo Checking this PC for Cosmic Co-op. This takes up to a minute...
Galaxy2Coop.exe --diagnose
echo.
type diagnose.txt
echo.
echo The result was saved as diagnose.txt in this folder. Send that file if the game has a problem.
pause
