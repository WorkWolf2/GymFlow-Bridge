@echo off
setlocal enabledelayedexpansion
title Installa GymFlow Bridge come Servizio Windows
cd /d "%~dp0"

:: Richiedi permessi elevati (Administrator)
net session >nul 2>&1
if errorlevel 1 (
    echo [ERRORE] Esegui questo script come Amministratore (Tasto destro -> Esegui come amministratore).
    pause
    exit /b 1
)

echo ========================================================
echo   INSTALLAZIONE SERVIZIO WINDOWS: GymFlowBridge
echo ========================================================
echo.

set "BIN_PATH=%~dp0target\release\gymflow-bridge.exe"

if not exist "%BIN_PATH%" (
    echo Compilazione release in corso...
    cargo build --release
    if errorlevel 1 (
        echo [ERRORE] Compilazione fallita.
        pause
        exit /b 1
    )
)

:: Arresta ed elimina eventuale servizio precedente
sc.exe stop GymFlowBridge >nul 2>&1
timeout /t 2 /nobreak >nul
sc.exe delete GymFlowBridge >nul 2>&1

:: Crea il servizio con avvio automatico
echo Creazione servizio GymFlowBridge...
sc.exe create GymFlowBridge binPath= "\"%BIN_PATH%\" --service" start= auto DisplayName= "GymFlow NFC Bridge"
if errorlevel 1 (
    echo [ERRORE] Creazione del servizio fallita.
    pause
    exit /b 1
)

:: Configura riavvio automatico in caso di crash (ogni 5 secondi)
echo Configurazione riavvio automatico dopo crash...
sc.exe failure GymFlowBridge reset= 86400 actions= restart/5000/restart/5000/restart/5000

:: Imposta descrizione
sc.exe description GymFlowBridge "Servizio bridge locale per la gestione ingressi NFC e tornelli GymFlow."

:: Avvia il servizio
echo Avvio del servizio in corso...
sc.exe start GymFlowBridge

echo.
echo ========================================================
echo [SUCCESSO] Il servizio GymFlowBridge e' stato installato
echo ed avviato con successo.
echo ========================================================
pause
