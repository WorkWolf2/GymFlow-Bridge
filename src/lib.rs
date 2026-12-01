use anyhow::Result;
use chrono::Utc;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;

pub mod api;
pub mod config;
pub mod local;
pub mod nfc;
#[cfg(windows)]
pub mod service;
pub mod vps;

use api::electron::{ElectronEvent, ElectronServer};
use api::http::{create_router, AppState};
use config::Config;
use local::db::LocalDatabase;
use local::sync::SyncManager;
use nfc::listener::{start_nfc_listener, ScanProcessor};
use vps::client::VpsClient;

pub async fn run_bridge<F>(shutdown_signal: F) -> Result<()>
where
    F: Future<Output = ()>,
{
    // Installa il CryptoProvider di Rustls (ring) per le connessioni TLS/WSS
    let _ = rustls::crypto::ring::default_provider().install_default();

    // Carica configurazione
    let config = Config::load("config.toml");

    tracing::info!("================================================");
    tracing::info!("   GYMFLOW NFC BRIDGE v1.0 (Rust)              ");
    tracing::info!("================================================");
    tracing::info!("VPS URL        : {}", config.vps.url);
    tracing::info!("Device ID      : {}", config.vps.device_id);
    tracing::info!("Door Reader    : {}:{}", config.door.host, config.door.port);
    tracing::info!("NFC Event Port : {}", config.local.nfc_event_port);
    tracing::info!("Electron WS    : ws://127.0.0.1:{}", config.local.electron_ws_port);
    tracing::info!("Local HTTP API : http://127.0.0.1:{}", config.local.http_port);
    tracing::info!("Database SQLite: {}", config.local.db_path);
    tracing::info!("================================================");

    // 1. Inizializza Database SQLite locale
    let db = LocalDatabase::open(&config.local.db_path)?;

    // 2. Client WebSocket VPS con stato
    let (vps_client, mut vps_status_rx) = VpsClient::new(config.clone(), db.clone());

    // 3. Server WebSocket per Electron
    let (electron_server, tx_events) =
        ElectronServer::new(config.clone(), db.clone(), vps_client.clone());

    // 4. SyncManager per sincronizzazione accessi offline
    let sync_manager = Arc::new(SyncManager::new(
        config.clone(),
        db.clone(),
        vps_client.clone(),
    ));

    // Task per ascoltare cambi di stato VPS, sincronizzare log offline e inoltrare notifiche a Electron
    let tx_events_vps = tx_events.clone();
    let sync_manager_vps = sync_manager.clone();
    tokio::spawn(async move {
        while let Some(online) = vps_status_rx.recv().await {
            let now = Utc::now().timestamp();
            if online {
                let synced_count = sync_manager_vps.sync_offline_scans().await;
                let _ = tx_events_vps.send(ElectronEvent::VpsConnected {
                    pending_synced: synced_count,
                    timestamp: now,
                });
            } else {
                let _ = tx_events_vps.send(ElectronEvent::VpsDisconnected {
                    fallback_active: true,
                    timestamp: now,
                });
            }
        }
    });

    // Task periodico per sync accessi offline e aggiornamento tessere
    let sync_manager_periodic = sync_manager.clone();
    let vps_client_periodic = vps_client.clone();
    let sync_interval_secs = config.fallback.sync_interval_seconds;
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(sync_interval_secs));
        loop {
            interval.tick().await;
            sync_manager_periodic.sync_offline_scans().await;
            if vps_client_periodic.is_connected() {
                vps_client_periodic.request_cards_sync().await;
            }
        }
    });

    // 5. ScanProcessor (orchestratore scansioni e ingressi)
    let processor = ScanProcessor::new(
        config.clone(),
        db.clone(),
        vps_client.clone(),
        tx_events.clone(),
    );

    // 6. Avvia NFC Event Server (ER750)
    let config_nfc = config.clone();
    let processor_nfc = processor.clone();
    tokio::spawn(async move {
        start_nfc_listener(config_nfc, processor_nfc).await;
    });

    // 7. Avvia Electron WebSocket Server (:8788)
    let electron_server_bg = electron_server.clone();
    tokio::spawn(async move {
        electron_server_bg.run().await;
    });

    // 8. Avvia Local HTTP API Axum (:8787)
    let app_state = AppState {
        config: config.clone(),
        db: db.clone(),
        vps_client: vps_client.clone(),
        processor: processor.clone(),
    };
    let app = create_router(app_state);
    let http_addr: SocketAddr = format!("127.0.0.1:{}", config.local.http_port).parse()?;
    let listener = TcpListener::bind(http_addr).await?;
    tracing::info!("[HTTP] API locale pronta su http://{}", http_addr);

    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            tracing::error!("[HTTP] Errore server Axum: {}", e);
        }
    });

    tracing::info!("Tutti i servizi del bridge sono operativi.");

    // Attendi segnale di stop
    shutdown_signal.await;
    tracing::info!("Arresto del GymFlow Bridge in corso...");

    Ok(())
}
