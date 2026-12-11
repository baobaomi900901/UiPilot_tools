@echo off
setlocal
where uv >nul 2>nul
if not errorlevel 1 (
  call uv run "%~dp0scripts\build-desktop.py" %*
  goto finished
)
where py >nul 2>nul
if not errorlevel 1 (
  call py -3 -X utf8 "%~dp0scripts\build-desktop.py" %*
  goto finished
)
where python >nul 2>nul
if not errorlevel 1 (
  call python -X utf8 "%~dp0scripts\build-desktop.py" %*
  goto finished
)
echo Python 3.10+ is required. Install Python and run Pack.cmd again.
pause
exit /b 1
:finished
set "packExit=%errorlevel%"
pause
exit /b %packExit%
