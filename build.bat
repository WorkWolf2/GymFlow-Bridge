@echo off
title Build GymFlow Bridge
cd /d "%~dp0"

echo Compilazione in modalità Release di GymFlow Bridge...
cargo build --release
if errorlevel 1 (
    echo [ERRORE] Compilazione fallita.
    pause
    exit /b 1
)

echo [SUCCESSO] Eseguibile generato in target\release\gymflow-bridge.exe
pause
