@echo off
setlocal
powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy RemoteSigned -File "%~dp0run-windows-plugin-tests.ps1" -CandidateDirectory "%~dp0..\plugins" %*
exit /b %errorlevel%
