@echo off
echo Tip: the game can do this itself: Co-op ^> Advanced ^> Run a room server on this PC. Use this window on a PC that doesn't run the game.
cd /d "%~dp0"
coop_relay.exe --port 27016
pause
