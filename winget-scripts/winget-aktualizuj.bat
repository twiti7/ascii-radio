@echo off
setlocal EnableExtensions
chcp 65001 >nul

:: ================= KONFIGURACJA =================
set "PACKAGE_ID=twiti7.ascii-radio"
set "URL_TEMPLATE=https://github.com/twiti7/ascii-radio/releases/download/v{VERSION}/ascii-radio-{VERSION}-x86_64-pc-windows-msvc.zip"
set "RELEASE_NOTES_TEMPLATE=https://github.com/twiti7/ascii-radio/releases/tag/v{VERSION}"
set "OUT_DIR=%~dp0manifests"
:: ================================================

echo ==============================================
echo   WINGET - Aktualizacja pakietu (Upgrade PR)
echo   Pakiet: %PACKAGE_ID%
echo ==============================================
echo.

call :CheckWingetCreate
if errorlevel 1 goto :EndError

set "NEW_VERSION=%~1"
if "%NEW_VERSION%"=="" (
    set /p "NEW_VERSION=Podaj nowy numer wersji (np. 0.1.3): "
)
if "%NEW_VERSION%"=="" (
    echo [BLAD] Nie podano numeru wersji.
    goto :EndError
)

if /i "%NEW_VERSION:~0,1%"=="v" set "NEW_VERSION=%NEW_VERSION:~1%"

call set "NEW_URL=%%URL_TEMPLATE:{VERSION}=%NEW_VERSION%%%"
call set "RELEASE_NOTES_URL=%%RELEASE_NOTES_TEMPLATE:{VERSION}=%NEW_VERSION%%%"

echo.
echo Aktualizuje pakiet %PACKAGE_ID% do wersji %NEW_VERSION%...
echo URL paczki:    %NEW_URL%
echo Release notes: %RELEASE_NOTES_URL%
echo Katalog wyj.:  %OUT_DIR%
echo.

"%WINGETCREATE_EXE%" update "%PACKAGE_ID%" -v "%NEW_VERSION%" -u "%NEW_URL%" --release-notes-url "%RELEASE_NOTES_URL%" -o "%OUT_DIR%" -s
if errorlevel 1 (
    echo.
    echo [BLAD] Aktualizacja nie powiodla sie.
    echo Sprawdz czy:
    echo  1. Wydanie v%NEW_VERSION% jest juz opublikowane na GitHub Releases.
    echo  2. Pierwsza wersja pakietu zostala juz zaakceptowana w microsoft/winget-pkgs.
    goto :EndError
)

echo.
echo ==============================================
echo   GOTOWE! Pull Request dla %NEW_VERSION% wyslany.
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
