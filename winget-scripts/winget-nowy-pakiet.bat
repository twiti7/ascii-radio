@echo off
setlocal EnableExtensions
chcp 65001 >nul

echo ==============================================
echo   WINGET - Wyslanie nowego pakietu (PR)
echo   Pakiet: twiti7.ascii-radio
echo ==============================================
echo.

set "MANIFEST_DIR=%~dp0manifests\t\twiti7\ascii-radio\0.1.2"
if not "%~1"=="" set "MANIFEST_DIR=%~1"

if not exist "%MANIFEST_DIR%" (
    echo [BLAD] Nie znaleziono folderu manifestu:
    echo   %MANIFEST_DIR%
    goto :EndError
)

call :CheckWingetCreate
if errorlevel 1 goto :EndError

echo [1/2] Sprawdzanie poprawnosci manifestu...
echo Katalog: %MANIFEST_DIR%
echo.
winget validate --manifest "%MANIFEST_DIR%"
if errorlevel 1 (
    echo.
    echo [BLAD] Walidacja manifestu nie powiodla sie.
    goto :EndError
)

echo.
echo [2/2] Wysylanie Pull Requesta do microsoft/winget-pkgs...
echo (Przy pierwszym uruchomieniu otworzy sie logowanie GitHub.)
echo.
"%WINGETCREATE_EXE%" submit "%MANIFEST_DIR%"
if errorlevel 1 (
    echo.
    echo [BLAD] Wyslanie Pull Requesta nie powiodlo sie.
    goto :EndError
)

echo.
echo ==============================================
echo   GOTOWE! Pull Request zostal wyslany.
echo ==============================================
echo.
pause
exit /b 0

:CheckWingetCreate
set "WINGETCREATE_EXE="
for /f "delims=" %%I in ('where wingetcreate 2^>nul') do (
    if not defined WINGETCREATE_EXE set "WINGETCREATE_EXE=%%I"
)
if defined WINGETCREATE_EXE exit /b 0

if exist "%LOCALAPPDATA%\Microsoft\WindowsApps\wingetcreate.exe" (
    set "WINGETCREATE_EXE=%LOCALAPPDATA%\Microsoft\WindowsApps\wingetcreate.exe"
    exit /b 0
)

if exist "%LOCALAPPDATA%\Microsoft\WinGet\Links\wingetcreate.exe" (
    set "WINGETCREATE_EXE=%LOCALAPPDATA%\Microsoft\WinGet\Links\wingetcreate.exe"
    exit /b 0
)

echo [INFO] Nie znaleziono narzedzia wingetcreate. Instaluje...
winget install --id Microsoft.WingetCreate -e --accept-source-agreements --accept-package-agreements
if errorlevel 1 (
    echo [BLAD] Nie udalo sie zainstalowac Microsoft.WingetCreate.
    exit /b 1
)

if exist "%LOCALAPPDATA%\Microsoft\WindowsApps\wingetcreate.exe" (
    set "WINGETCREATE_EXE=%LOCALAPPDATA%\Microsoft\WindowsApps\wingetcreate.exe"
    exit /b 0
)

if exist "%LOCALAPPDATA%\Microsoft\WinGet\Links\wingetcreate.exe" (
    set "WINGETCREATE_EXE=%LOCALAPPDATA%\Microsoft\WinGet\Links\wingetcreate.exe"
    exit /b 0
)

echo [INFO] Zainstalowano wingetcreate. Uruchom skrypt ponownie.
exit /b 1

:EndError
echo.
pause
exit /b 1
