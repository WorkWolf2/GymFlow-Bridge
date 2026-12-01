@echo off
title GymFlow NFC Bridge
cd /d "%~dp0"

echo ========================================================
echo         GYMFLOW - NFC ACCESS BRIDGE (Rust)
echo ========================================================
echo.

if not exist "target\release\gymflow-bridge.exe" (
    echo Compilazione in corso [release]...
    cargo build --release
    if errorlevel 1 (
        echo Errore durante la compilazione.
        pause
        exit /b 1
    )
)

echo Avvio GymFlow Bridge...
target\release\gymflow-bridge.exe
pause
