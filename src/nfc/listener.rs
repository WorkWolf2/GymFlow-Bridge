use crate::api::electron::ElectronEvent;
use crate::config::Config;
use crate::local::db::{AccessLogEntry, Card, LocalDatabase};
use crate::nfc::door;
use crate::nfc::parser::{self, is_rfid_event, parse_er750_event, ER750_EVENT_PACKET_SIZE};
use crate::vps::client::VpsClient;
use chrono::Utc;
use serde_json::json;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use uuid::Uuid;

pub struct ScanProcessor {
    config: Config,
    db: LocalDatabase,
    vps_client: Arc<VpsClient>,
    tx_events: broadcast::Sender<ElectronEvent>,
}

impl ScanProcessor {
    pub fn new(
        config: Config,
        db: LocalDatabase,
        vps_client: Arc<VpsClient>,
        tx_events: broadcast::Sender<ElectronEvent>,
    ) -> Arc<Self> {
        Arc::new(Self {
            config,
            db,
            vps_client,
            tx_events,
        })
    }

    pub async fn process_scan(&self, raw_tag: &str, device_ip: &str) -> serde_json::Value {
        let tag_uid = parser::normalize_tag(raw_tag);
        if tag_uid.is_empty() {
            return json!({
                "granted": false,
                "command": "DENY",
                "message": "Tag vuoto o non valido"
            });
        }

        tracing::info!("=======================================");
        tracing::info!("[SCAN] Ricevuto Tag UID: {} (da {})", tag_uid, device_ip);

        // Controllo deduplicazione scansione
        match self.db.is_duplicate_scan(&tag_uid, self.config.local.scan_dedup_seconds) {
            Ok(true) => {
                tracing::warn!("[SCAN] Tag {} duplicato ignorato (entro {}s)", tag_uid, self.config.local.scan_dedup_seconds);
                return json!({
                    "granted": false,
                    "command": "DENY",
                    "message": "Scansione duplicata ignorata"
                });
            }
            Err(e) => {
                tracing::error!("[SCAN] Errore verifica dedup: {}", e);
            }
            _ => {}
        }

        let mut vps_ok = false;
        let mut result_json = json!({});

        // 1. Prova con VPS se connessa
        if self.vps_client.is_connected() {
            let request_id = Uuid::new_v4().to_string();
            tracing::info!("[SCAN] Invio richiesta validazione VPS (req: {})...", request_id);

            match self.vps_client.send_scan(&request_id, &tag_uid, device_ip, Duration::from_millis(3000)).await {
                Ok(res) => {
                    vps_ok = true;
                    let granted = res.granted;
                    let command = res.command.unwrap_or_else(|| if granted { "OPEN".to_string() } else { "DENY".to_string() });
                    let relay_seconds = res.relay_seconds.unwrap_or(self.config.door.default_open_seconds);
                    let now = Utc::now().timestamp();

                    tracing::info!("[SCAN] Risposta VPS: granted={}, cmd={}, member={:?}", granted, command, res.member_name);

                    // Aggiorna/memorizza card localmente per futuri fallback offline
                    if let (Some(ref m_id), Some(ref m_name)) = (&res.member_id, &res.member_name) {
                        let expires_at = res.subscription_expires.as_deref().and_then(crate::vps::client::parse_expiration_timestamp);
                        let _ = self.db.upsert_card(&Card {
                            tag_uid: tag_uid.clone(),
                            member_id: m_id.clone(),
                            member_name: m_name.clone(),
                            member_photo_url: res.member_photo_url.clone(),
                            subscription_expires_at: expires_at,
                            access_allowed: granted,
                            synced_at: now,
                        });
                    }

                    // Se concesso e comando OPEN -> apri porta
                    let mut door_opened = false;
                    if granted && command == "OPEN" {
                        let door_cfg = self.config.door.clone();
                        tokio::spawn(async move {
                            let _ = door::open_door(
                                &door_cfg.host,
                                door_cfg.port,
                                relay_seconds,
                                door_cfg.connect_timeout_ms,
                                door_cfg.read_timeout_ms,
                            ).await;
                        });
                        door_opened = true;
                    }

                    // Registra in access_log locale
                    let _ = self.db.log_access(&AccessLogEntry {
                        id: None,
                        tag_uid: tag_uid.clone(),
                        member_id: res.member_id.clone(),
                        member_name: res.member_name.clone(),
                        scanned_at: now,
                        result: if granted { "GRANTED".to_string() } else { "DENIED".to_string() },
                        reason: res.message.clone(),
                        source: "VPS".to_string(),
                        door_opened,
                        synced: true,
                    });

                    // Notifica a Electron
                    let _ = self.tx_events.send(ElectronEvent::NfcScan {
                        tag_uid: tag_uid.clone(),
                        granted,
                        member_id: res.member_id.clone(),
                        member_name: res.member_name.clone(),
                        member_photo_url: res.member_photo_url.clone(),
                        subscription_expires: res.subscription_expires.clone(),
                        reason: res.message.clone(),
                        source: "VPS".to_string(),
                        timestamp: now,
                    });

                    result_json = json!({
                        "granted": granted,
                        "command": command,
                        "message": res.message,
                        "memberName": res.member_name,
                        "memberId": res.member_id,
                        "source": "VPS"
                    });
                }
                Err(e) => {
                    tracing::warn!("[SCAN] Fallita validazione VPS: {}. Attivazione fallback locale.", e);
                }
            }
        } else {
            tracing::warn!("[SCAN] VPS non connessa. Avvio verifica fallback locale.");
        }

        // 2. Fallback locale se VPS non ha risposto
        if !vps_ok {
            result_json = self.execute_local_fallback(&tag_uid).await;
        }

        tracing::info!("=======================================");
        result_json
    }

    async fn execute_local_fallback(&self, tag_uid: &str) -> serde_json::Value {
        let now = Utc::now().timestamp();

        if !self.config.fallback.enabled {
            tracing::warn!("[FALLBACK] Fallback locale disabilitato da configurazione. Accesso negato.");
            return json!({
                "granted": false,
                "command": "DENY",
                "message": "VPS offline e fallback disabilitato",
                "source": "LOCAL_FALLBACK"
            });
        }

        let card_lookup = self.db.lookup_card(tag_uid);
        match card_lookup {
            Ok(Some(card)) => {
                let mut granted = card.access_allowed;
                let mut reason = None;

                if granted && self.config.fallback.check_expiry {
                    if let Some(exp) = card.subscription_expires_at {
                        if now > exp {
                            granted = false;
                            reason = Some("Abbonamento scaduto (verifica locale)".to_string());
                        }
                    }
                }

                if !granted && reason.is_none() {
                    reason = Some("Accesso non consentito per questa tessera".to_string());
                }

                let mut door_opened = false;
                if granted {
                    let door_cfg = self.config.door.clone();
                    tokio::spawn(async move {
                        let _ = door::open_door(
                            &door_cfg.host,
                            door_cfg.port,
                            door_cfg.default_open_seconds,
                            door_cfg.connect_timeout_ms,
                            door_cfg.read_timeout_ms,
                        ).await;
                    });
                    door_opened = true;
                }

                let _ = self.db.log_access(&AccessLogEntry {
                    id: None,
                    tag_uid: tag_uid.to_string(),
                    member_id: Some(card.member_id.clone()),
                    member_name: Some(card.member_name.clone()),
                    scanned_at: now,
                    result: if granted { "GRANTED".to_string() } else { "DENIED".to_string() },
                    reason: reason.clone(),
                    source: "LOCAL_FALLBACK".to_string(),
                    door_opened,
                    synced: false,
                });

                let _ = self.tx_events.send(ElectronEvent::NfcScan {
                    tag_uid: tag_uid.to_string(),
                    granted,
                    member_id: Some(card.member_id.clone()),
                    member_name: Some(card.member_name.clone()),
                    member_photo_url: card.member_photo_url.clone(),
                    subscription_expires: card.subscription_expires_at.map(|e| e.to_string()),
                    reason: reason.clone(),
                    source: "LOCAL_FALLBACK".to_string(),
                    timestamp: now,
                });

                json!({
                    "granted": granted,
                    "command": if granted { "OPEN" } else { "DENY" },
                    "message": reason,
                    "memberName": card.member_name,
                    "memberId": card.member_id,
                    "source": "LOCAL_FALLBACK"
                })
            }
            Ok(None) => {
                tracing::warn!("[FALLBACK] Tessera {} sconosciuta nel database locale", tag_uid);
                let reason = "Tessera sconosciuta nel database locale".to_string();

                let _ = self.db.log_access(&AccessLogEntry {
                    id: None,
                    tag_uid: tag_uid.to_string(),
                    member_id: None,
                    member_name: None,
                    scanned_at: now,
                    result: "DENIED".to_string(),
                    reason: Some(reason.clone()),
                    source: "LOCAL_FALLBACK".to_string(),
                    door_opened: false,
                    synced: false,
                });

                let _ = self.tx_events.send(ElectronEvent::NfcScan {
                    tag_uid: tag_uid.to_string(),
                    granted: false,
                    member_id: None,
                    member_name: None,
                    member_photo_url: None,
                    subscription_expires: None,
                    reason: Some(reason.clone()),
                    source: "LOCAL_FALLBACK".to_string(),
                    timestamp: now,
                });

                json!({
                    "granted": false,
                    "command": "DENY",
                    "message": reason,
                    "source": "LOCAL_FALLBACK"
                })
            }
            Err(e) => {
                tracing::error!("[FALLBACK] Errore lettura DB locale: {}", e);
                json!({
                    "granted": false,
                    "command": "DENY",
                    "message": format!("Errore DB locale: {}", e),
                    "source": "LOCAL_FALLBACK"
                })
            }
        }
    }
}

pub async fn start_nfc_listener(config: Config, processor: Arc<ScanProcessor>) {
    let addr = format!("0.0.0.0:{}", config.local.nfc_event_port);
    let listener = match TcpListener::bind(&addr).await {
        Ok(l) => {
            tracing::info!("================================================");
            tracing::info!("ER750 NFC EVENT SERVER");
            tracing::info!("In ascolto su: {}", addr);
            tracing::info!("================================================");
            l
        }
        Err(e) => {
            tracing::error!("Impossibile avviare NFC Event Server su {}: {}", addr, e);
            return;
        }
    };

    let server_start_time = Instant::now();
    let flush_window = Duration::from_millis(config.local.startup_buffer_flush_ms);

    while let Ok((stream, peer)) = listener.accept().await {
        let proc = processor.clone();
        tokio::spawn(async move {
            handle_nfc_connection(stream, peer, proc, server_start_time, flush_window).await;
        });
    }
}

async fn handle_nfc_connection(
    mut stream: TcpStream,
    peer: SocketAddr,
    processor: Arc<ScanProcessor>,
    server_start_time: Instant,
    flush_window: Duration,
) {
    let peer_ip = peer.ip().to_string();
    tracing::info!("[EVENT] Nuova connessione NFC ER750 da {}", peer);

    let mut buffer = Vec::new();
    let mut temp_buf = [0u8; 1024];

    loop {
        match stream.read(&mut temp_buf).await {
            Ok(0) => {
                tracing::info!("[EVENT] Connessione chiusa dall'ER750 ({})", peer);
                break;
            }
            Ok(n) => {
                // Buffer flush all'avvio del server: scarta i byte accumulati nei primi N ms
                if server_start_time.elapsed() < flush_window {
                    tracing::warn!("[EVENT] Buffer flush attivo: scartati {} byte residui all'avvio", n);
                    continue;
                }

                buffer.extend_from_slice(&temp_buf[..n]);

                // Estrai tutti i pacchetti da 42 byte completi presenti nel buffer
                while buffer.len() >= ER750_EVENT_PACKET_SIZE {
                    let packet = buffer.drain(..ER750_EVENT_PACKET_SIZE).collect::<Vec<u8>>();

                    match parse_er750_event(&packet) {
                        Ok(event) => {
                            tracing::info!(
                                "[EVENT] Rilevato {} - UID: {} (Device: {})",
                                event.data_type_name,
                                event.tag_uid,
                                event.device_name
                            );

                            if is_rfid_event(event.data_type) {
                                let proc_clone = processor.clone();
                                let ip_clone = peer_ip.clone();
                                tokio::spawn(async move {
                                    proc_clone.process_scan(&event.tag_uid, &ip_clone).await;
                                });
                            } else {
                                tracing::debug!("[EVENT] Evento non RFID ({}), ignorato", event.data_type);
                            }
                        }
                        Err(e) => {
                            tracing::warn!("[EVENT] Errore parsing pacchetto ER750: {}", e);
                        }
                    }
                }
            }
            Err(e) => {
                tracing::warn!("[EVENT] Errore lettura TCP da {}: {}", peer, e);
                break;
            }
        }
    }
}
