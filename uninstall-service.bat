@echo off
title Disinstalla Servizio GymFlowBridge
cd /d "%~dp0"

net session >nul 2>&1
if errorlevel 1 (
    echo [ERRORE] Esegui questo script come Amministratore.
    pause
    exit /b 1
)

echo ========================================================
echo   DISINSTALLAZIONE SERVIZIO WINDOWS: GymFlowBridge
echo ========================================================
echo.

sc.exe stop GymFlowBridge
timeout /t 2 /nobreak >nul
sc.exe delete GymFlowBridge

echo.
echo ========================================================
echo [SUCCESSO] Servizio GymFlowBridge rimosso con successo.
echo ========================================================
pause
