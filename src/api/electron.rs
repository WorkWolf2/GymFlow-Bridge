use crate::config::Config;
use crate::local::db::{AccessLogEntry, LocalDatabase};
use crate::nfc::door;
use crate::vps::client::VpsClient;
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event")]
pub enum ElectronEvent {
    #[serde(rename = "nfc_scan")]
    NfcScan {
        #[serde(rename = "tagUid")]
        tag_uid: String,
        granted: bool,
        #[serde(rename = "memberId", skip_serializing_if = "Option::is_none")]
        member_id: Option<String>,
        #[serde(rename = "memberName", skip_serializing_if = "Option::is_none")]
        member_name: Option<String>,
        #[serde(rename = "memberPhotoUrl", skip_serializing_if = "Option::is_none")]
        member_photo_url: Option<String>,
        #[serde(rename = "subscriptionExpires", skip_serializing_if = "Option::is_none")]
        subscription_expires: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        source: String, // 'VPS' | 'LOCAL_FALLBACK'
        timestamp: i64,
    },
    #[serde(rename = "vps_connected")]
    VpsConnected {
        #[serde(rename = "pendingSynced")]
        pending_synced: u32,
        timestamp: i64,
    },
    #[serde(rename = "vps_disconnected")]
    VpsDisconnected {
        #[serde(rename = "fallbackActive")]
        fallback_active: bool,
        timestamp: i64,
    },
    #[serde(rename = "door_opened")]
    DoorOpened {
        #[serde(rename = "triggeredBy")]
        triggered_by: String, // "NFC" | "MANUAL" | "REMOTE"
        seconds: u8,
        timestamp: i64,
    },
    #[serde(rename = "status_response")]
    StatusResponse {
        #[serde(rename = "vpsConnected")]
        vps_connected: bool,
        #[serde(rename = "fallbackActive")]
        fallback_active: bool,
        #[serde(rename = "localCardsCount")]
        local_cards_count: i64,
        #[serde(rename = "pendingSync")]
        pending_sync: i64,
        #[serde(rename = "doorHost")]
        door_host: String,
        #[serde(rename = "doorPort")]
        door_port: u16,
        #[serde(rename = "uptimeSeconds")]
        uptime_seconds: u64,
    },
    #[serde(rename = "last_scans_response")]
    LastScansResponse {
        scans: Vec<AccessLogEntry>,
    },
}

#[derive(Debug, Deserialize)]
#[serde(tag = "command")]
pub enum ElectronCommand {
    #[serde(rename = "open_door")]
    OpenDoor { seconds: Option<u8> },
    #[serde(rename = "get_status")]
    GetStatus,
    #[serde(rename = "get_last_scans")]
    GetLastScans { limit: Option<u32> },
}

pub struct ElectronServer {
    config: Config,
    db: LocalDatabase,
    vps_client: Arc<VpsClient>,
    tx_events: broadcast::Sender<ElectronEvent>,
    start_time: std::time::Instant,
}

impl ElectronServer {
    pub fn new(
        config: Config,
        db: LocalDatabase,
        vps_client: Arc<VpsClient>,
    ) -> (Arc<Self>, broadcast::Sender<ElectronEvent>) {
        let (tx_events, _) = broadcast::channel(100);
        let server = Arc::new(Self {
            config,
            db,
            vps_client,
            tx_events: tx_events.clone(),
            start_time: std::time::Instant::now(),
        });

        (server, tx_events)
    }

    pub async fn run(self: Arc<Self>) {
        let addr = format!("127.0.0.1:{}", self.config.local.electron_ws_port);
        let listener = match TcpListener::bind(&addr).await {
            Ok(l) => {
                tracing::info!("[ELECTRON] WebSocket server in ascolto su ws://{}", addr);
                l
            }
            Err(e) => {
                tracing::error!("[ELECTRON] Impossibile avviare il server WebSocket su {}: {}", addr, e);
                return;
            }
        };

        while let Ok((stream, peer)) = listener.accept().await {
            let server_clone = self.clone();
            tokio::spawn(async move {
                handle_electron_client(server_clone, stream, peer).await;
            });
        }
    }
}

async fn handle_electron_client(
    server: Arc<ElectronServer>,
    stream: TcpStream,
    peer: SocketAddr,
) {
    tracing::info!("[ELECTRON] Nuovo client connesso da {}", peer);

    let ws_stream = match accept_async(stream).await {
        Ok(ws) => ws,
        Err(e) => {
            tracing::warn!("[ELECTRON] Handshake fallito con {}: {}", peer, e);
            return;
        }
    };

    let (mut ws_tx, mut ws_rx) = ws_stream.split();
    let mut rx_events = server.tx_events.subscribe();

    // Invia subito lo stato corrente al client appena connesso
    let initial_status = ElectronEvent::StatusResponse {
        vps_connected: server.vps_client.is_connected(),
        fallback_active: !server.vps_client.is_connected(),
        local_cards_count: server.db.count_cards().unwrap_or(0),
        pending_sync: server.db.count_unsynced_scans().unwrap_or(0),
        door_host: server.config.door.host.clone(),
        door_port: server.config.door.port,
        uptime_seconds: server.start_time.elapsed().as_secs(),
    };
    if let Ok(json) = serde_json::to_string(&initial_status) {
        let _ = ws_tx.send(Message::Text(json)).await;
    }

    loop {
        tokio::select! {
            // Ricezione comandi da Electron
            msg_opt = ws_rx.next() => {
                match msg_opt {
                    Some(Ok(Message::Text(text))) => {
                        handle_client_command(&server, &text, &mut ws_tx).await;
                    }
                    Some(Ok(Message::Ping(p))) => {
                        let _ = ws_tx.send(Message::Pong(p)).await;
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        tracing::info!("[ELECTRON] Client disconnesso {}", peer);
                        break;
                    }
                    Some(Err(e)) => {
                        tracing::warn!("[ELECTRON] Errore lettura WebSocket da {}: {}", peer, e);
                        break;
                    }
                    _ => {}
                }
            }

            // Push eventi a Electron
            event_res = rx_events.recv() => {
                if let Ok(event) = event_res {
                    if let Ok(json) = serde_json::to_string(&event) {
                        if let Err(e) = ws_tx.send(Message::Text(json)).await {
                            tracing::warn!("[ELECTRON] Errore invio evento al client {}: {}", peer, e);
                            break;
                        }
                    }
                }
            }
        }
    }
}

async fn handle_client_command(
    server: &Arc<ElectronServer>,
    text: &str,
    ws_tx: &mut futures_util::stream::SplitSink<tokio_tungstenite::WebSocketStream<TcpStream>, Message>,
) {
    tracing::debug!("[ELECTRON] Comando ricevuto: {}", text);

    match serde_json::from_str::<ElectronCommand>(text) {
        Ok(ElectronCommand::OpenDoor { seconds }) => {
            let sec = seconds.unwrap_or(server.config.door.default_open_seconds);
            let door_cfg = server.config.door.clone();
            let tx_events = server.tx_events.clone();

            tokio::spawn(async move {
                let res = door::open_door(
                    &door_cfg.host,
                    door_cfg.port,
                    sec,
                    door_cfg.connect_timeout_ms,
                    door_cfg.read_timeout_ms,
                ).await;

                if res.is_ok() {
                    let _ = tx_events.send(ElectronEvent::DoorOpened {
                        triggered_by: "MANUAL".to_string(),
                        seconds: sec,
                        timestamp: Utc::now().timestamp(),
                    });
                }
            });
        }
        Ok(ElectronCommand::GetStatus) => {
            let status = ElectronEvent::StatusResponse {
                vps_connected: server.vps_client.is_connected(),
                fallback_active: !server.vps_client.is_connected(),
                local_cards_count: server.db.count_cards().unwrap_or(0),
                pending_sync: server.db.count_unsynced_scans().unwrap_or(0),
                door_host: server.config.door.host.clone(),
                door_port: server.config.door.port,
                uptime_seconds: server.start_time.elapsed().as_secs(),
            };
            if let Ok(json) = serde_json::to_string(&status) {
                let _ = ws_tx.send(Message::Text(json)).await;
            }
        }
        Ok(ElectronCommand::GetLastScans { limit }) => {
            let l = limit.unwrap_or(20);
            let scans = server.db.get_last_scans(l).unwrap_or_default();
            let resp = ElectronEvent::LastScansResponse { scans };
            if let Ok(json) = serde_json::to_string(&resp) {
                let _ = ws_tx.send(Message::Text(json)).await;
            }
        }
        Err(e) => {
            tracing::warn!("[ELECTRON] Comando non valido: {} (Input: {})", e, text);
        }
    }
}
