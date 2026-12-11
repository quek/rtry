@echo off
setlocal

net session >nul 2>&1
if %errorlevel% neq 0 (
    echo [ERROR] Run as Administrator.
    pause
    exit /b 1
)

set BUILD_DLL=%~dp0target\release\rtry_tsf.dll
set INSTALL_DIR=%ProgramFiles%\rtry
set INSTALL_DLL=%INSTALL_DIR%\rtry_tsf.dll
set TABLE_SRC=%~dp0data\try.tbl
set DIC_SRC=%~dp0data\mazegaki.dic

set BUILD_CONFIG=%~dp0target\release\rtry-config.exe

if not exist "%BUILD_DLL%" (
    echo [ERROR] DLL not found: %BUILD_DLL%
    echo Run: cargo build --release
    pause
    exit /b 1
)

:: Without rtry-config.exe the settings menu silently does nothing.
if not exist "%BUILD_CONFIG%" (
    echo [ERROR] Config tool not found: %BUILD_CONFIG%
    echo Run: cargo build --release
    pause
    exit /b 1
)

if not exist "%INSTALL_DIR%" mkdir "%INSTALL_DIR%"

:: Check if DLL is locked by another process
copy /y "%BUILD_DLL%" "%INSTALL_DLL%" >nul 2>&1
if %errorlevel% neq 0 (
    echo [ERROR] DLL is locked. Checking processes:
    tasklist /m rtry_tsf.dll
    echo.
    echo Close the above processes and retry.
    pause
    exit /b 1
)
echo [OK] DLL copied to %INSTALL_DLL%

copy /y "%TABLE_SRC%" "%INSTALL_DIR%\try.tbl" >nul
echo [OK] try.tbl copied to %INSTALL_DIR%\try.tbl
if exist "%DIC_SRC%" (
    copy /y "%DIC_SRC%" "%INSTALL_DIR%\mazegaki.dic" >nul
    echo [OK] mazegaki.dic copied to %INSTALL_DIR%\mazegaki.dic
)

:: Configure %ProgramData%\rtry as the shared config directory (MSIX-safe).
:: ProgramData is excluded from MSIX/UWP file virtualization, so AppContainer
:: apps (Claude Desktop App, etc.) read the same file as desktop processes.
set CONFIG_DIR=%ProgramData%\rtry
if not exist "%CONFIG_DIR%" mkdir "%CONFIG_DIR%"
:: Grant local Users group "Modify" permission so rtry-config can save
:: without requiring administrator rights.
icacls "%CONFIG_DIR%" /grant *S-1-5-32-545:(OI)(CI)M >nul
echo [OK] Config dir configured: %CONFIG_DIR%

:: One-time migration: copy legacy %APPDATA%\rtry\config.json into ProgramData
:: if the new location does not yet have one.
set OLD_CONFIG=%APPDATA%\rtry\config.json
set NEW_CONFIG=%CONFIG_DIR%\config.json
if exist "%OLD_CONFIG%" (
    if not exist "%NEW_CONFIG%" (
        copy /y "%OLD_CONFIG%" "%NEW_CONFIG%" >nul
        echo [OK] Migrated config: %OLD_CONFIG% -^> %NEW_CONFIG%
    )
)

:: Copy config tool
copy /y "%BUILD_CONFIG%" "%INSTALL_DIR%\rtry-config.exe" >nul
if %errorlevel% neq 0 (
    echo [ERROR] Failed to copy rtry-config.exe. Close the settings window and retry.
    pause
    exit /b 1
)
echo [OK] rtry-config.exe copied to %INSTALL_DIR%\rtry-config.exe

regsvr32 /s "%INSTALL_DLL%"
if %errorlevel% equ 0 (
    echo [OK] DLL registered: %INSTALL_DLL%
) else (
    echo [ERROR] DLL registration failed.
)

pause
