@echo off
chcp 65001 >nul
setlocal EnableExtensions DisableDelayedExpansion

set "SCRIPT_DIR=%~dp0"
set "PACK_EXE=%SCRIPT_DIR%leonidasub-pack.exe"
set "DB_DIR=%SCRIPT_DIR%LeonidaSub\db"

if not exist "%PACK_EXE%" (
    echo [ERROR] Place leonidasub-pack.exe next to this script.
    pause
    exit /b 1
)

echo ====================================================================
echo   LeonidaSub - Install subtitles
echo   Source: Veyra-LocalizationPlus 2026.12.7 ^(GitHub Releases^)
echo ====================================================================
echo.
echo   Folder: "%DB_DIR%"
echo.
echo   [1] Lyrics, radio, ambient NPC, police dispatch  (~165 MiB, free 3 GiB)
echo   [2] Lyrics, radio, ambient NPC (no police)       (~30 MiB, free 200 MiB)
echo   [Q] Cancel
echo.
:select
set "CHOICE=1"
set /p "CHOICE=Select [1/2/Q] (default 1): "
setlocal EnableDelayedExpansion
if /i "!CHOICE!"=="Q" exit /b 0
if "!CHOICE!"=="1" goto full
if "!CHOICE!"=="2" goto fast
endlocal
goto select

:full
endlocal
"%PACK_EXE%" fetch "%DB_DIR%"
goto result

:fast
endlocal
"%PACK_EXE%" fetch "%DB_DIR%" --no-police

:result

if errorlevel 1 (
    echo.
    echo [ERROR] Check the error above and retry. Completed files will be skipped.
    pause
    exit /b 1
)

echo.
echo ====================================================================
echo   Subtitles installed
echo   PageUp: Toggle   End: Preview   Backslash: Settings
echo ====================================================================
pause
exit /b 0
