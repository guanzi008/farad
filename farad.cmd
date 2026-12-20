@echo off
setlocal
set "DIR=%~dp0"
where python3 >nul 2>nul
if %errorlevel%==0 (
    python3 "%DIR%tools\farad_cli.py" %*
) else (
    python "%DIR%tools\farad_cli.py" %*
)
exit /b %errorlevel%
