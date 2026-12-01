use crate::config::Config;
use crate::local::db::{Card, LocalDatabase};
use crate::nfc::door;
use crate::vps::protocol::{IncomingVpsMessage, OutgoingVpsMessage, ScanResultData};
use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::time::sleep;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

type PendingMap = Arc<Mutex<HashMap<String, oneshot::Sender<ScanResultData>>>>;

pub struct VpsClient {
    config: Config,
    db: LocalDatabase,
    connected: Arc<AtomicBool>,
    pending: PendingMap,
    tx_out: mpsc::Sender<OutgoingVpsMessage>,
}

impl VpsClient {
    pub fn new(config: Config, db: LocalDatabase) -> (Arc<Self>, mpsc::Receiver<bool>) {
        let (tx_out, rx_out) = mpsc::channel::<OutgoingVpsMessage>(100);
        let (status_tx, status_rx) = mpsc::channel::<bool>(32);

        let connected = Arc::new(AtomicBool::new(false));
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));

        let client = Arc::new(Self {
            config: config.clone(),
            db,
            connected: connected.clone(),
            pending: pending.clone(),
            tx_out,
        });

        // Avvia il loop di connessione e gestione WebSocket
        let client_bg = client.clone();
        tokio::spawn(async move {
            run_vps_loop(client_bg, config, rx_out, status_tx).await;
        });

        (client, status_rx)
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    pub fn clear_pending(&self, reason: &str) {
        let mut map = self.pending.lock();
        if !map.is_empty() {
            tracing::warn!("[VPS] Svuotamento di {} richieste SCAN pendenti ({})", map.len(), reason);
            map.clear();
        }
    }

    pub async fn request_cards_sync(&self) {
        let _ = self.tx_out.send(OutgoingVpsMessage::SYNC_CARDS {
            gym_id: self.config.vps.gym_id.clone(),
        }).await;
    }

    pub async fn send_scan(
        &self,
        request_id: &str,
        tag_uid: &str,
        device_ip: &str,
        timeout_duration: Duration,
    ) -> Result<ScanResultData> {
        let (tx, rx) = oneshot::channel();

        {
            let mut map = self.pending.lock();
            map.insert(request_id.to_string(), tx);
        }

        let msg = OutgoingVpsMessage::SCAN {
            request_id: request_id.to_string(),
            tag_uid: tag_uid.to_string(),
            device_id: self.config.vps.device_id.clone(),
            device_ip: device_ip.to_string(),
        };

        if let Err(e) = self.tx_out.send(msg).await {
            self.pending.lock().remove(request_id);
            anyhow::bail!("Impossibile accodare messaggio SCAN: {}", e);
        }

        match tokio::time::timeout(timeout_duration, rx).await {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(_)) => {
                anyhow::bail!("Connessione VPS interrotta durante l'attesa della risposta");
            }
            Err(_) => {
                self.pending.lock().remove(request_id);
                anyhow::bail!("Timeout validazione VPS ({}s)", timeout_duration.as_secs());
            }
        }
    }

    pub async fn send_command_result(&self, command_id: String, success: bool, message: Option<String>) {
        let _ = self.tx_out.send(OutgoingVpsMessage::COMMAND_RESULT {
            command_id,
            success,
            message,
        }).await;
    }
}

async fn run_vps_loop(
    client: Arc<VpsClient>,
    config: Config,
    mut rx_out: mpsc::Receiver<OutgoingVpsMessage>,
    status_tx: mpsc::Sender<bool>,
) {
    let ws_url = config.ws_url();
    let mut reconnect_delay = Duration::from_secs(2);

    loop {
        tracing::info!("[VPS] Connessione WebSocket a {}...", ws_url);

        match connect_async(&ws_url).await {
            Ok((ws_stream, response)) => {
                tracing::info!("[VPS] Connesso! HTTP status: {}", response.status());

                let (mut ws_tx, mut ws_rx) = ws_stream.split();

                // 1. Invio REGISTER
                let register_msg = OutgoingVpsMessage::REGISTER {
                    api_key: config.vps.bridge_key.clone(),
                    gym_id: config.vps.gym_id.clone(),
                    device_id: config.vps.device_id.clone(),
                };

                if let Ok(json_str) = serde_json::to_string(&register_msg) {
                    if let Err(e) = ws_tx.send(Message::Text(json_str)).await {
                        tracing::error!("[VPS] Errore invio REGISTER: {}", e);
                        sleep(Duration::from_secs(2)).await;
                        continue;
                    }
                }

                // Heartbeat timer: invio Ping ogni 20 secondi per evitare idle timeout da proxy/router Wi-Fi
                let mut ping_interval = tokio::time::interval(Duration::from_secs(20));
                ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                let mut last_activity = tokio::time::Instant::now();

                let mut ws_alive = true;
                while ws_alive {
                    tokio::select! {
                        // Keep-Alive / Heartbeat periodico
                        _ = ping_interval.tick() => {
                            let idle_time = tokio::time::Instant::now().duration_since(last_activity);
                            if idle_time > Duration::from_secs(45) {
                                tracing::warn!("[VPS] Heartbeat timeout: nessuna risposta negli ultimi {}s. Connessione considerata interrotta.", idle_time.as_secs());
                                ws_alive = false;
                            } else {
                                tracing::trace!("[VPS] Invio Ping keep-alive...");
                                if let Err(e) = ws_tx.send(Message::Ping(vec![])).await {
                                    tracing::warn!("[VPS] Errore invio Ping keep-alive: {}", e);
                                    ws_alive = false;
                                }
                            }
                        }

                        // Messaggi in arrivo dalla VPS
                        msg_opt = ws_rx.next() => {
                            match msg_opt {
                                Some(Ok(Message::Text(text))) => {
                                    last_activity = tokio::time::Instant::now();
                                    handle_incoming_text(&client, &config, &text, &status_tx).await;
                                }
                                Some(Ok(Message::Binary(_))) => {
                                    last_activity = tokio::time::Instant::now();
                                }
                                Some(Ok(Message::Ping(data))) => {
                                    last_activity = tokio::time::Instant::now();
                                    let _ = ws_tx.send(Message::Pong(data)).await;
                                }
                                Some(Ok(Message::Pong(_))) => {
                                    last_activity = tokio::time::Instant::now();
                                    tracing::trace!("[VPS] Ricevuto Pong keep-alive dal server");
                                }
                                Some(Ok(Message::Close(frame))) => {
                                    tracing::warn!("[VPS] Chiusura ricevuta dal server: {:?}", frame);
                                    ws_alive = false;
                                }
                                Some(Ok(_)) => {
                                    last_activity = tokio::time::Instant::now();
                                }
                                Some(Err(e)) => {
                                    tracing::warn!("[VPS] Errore lettura WebSocket: {}", e);
                                    ws_alive = false;
                                }
                                None => {
                                    tracing::warn!("[VPS] Stream WebSocket terminato.");
                                    ws_alive = false;
                                }
                            }
                        }

                        // Messaggi da inviare alla VPS
                        out_msg_opt = rx_out.recv() => {
                            if let Some(out_msg) = out_msg_opt {
                                if let Ok(json_str) = serde_json::to_string(&out_msg) {
                                    tracing::debug!("[VPS] TX: {}", json_str);
                                    if let Err(e) = ws_tx.send(Message::Text(json_str)).await {
                                        tracing::error!("[VPS] Errore scrittura WebSocket: {}", e);
                                        ws_alive = false;
                                    }
                                }
                            }
                        }
                    }
                }

                client.connected.store(false, Ordering::SeqCst);
                client.clear_pending("Connessione caduta");
                let _ = status_tx.send(false).await;
                tracing::warn!("[VPS] Connessione caduta. Riconnessione in corso...");
                reconnect_delay = Duration::from_secs(2); // reset dopo connessione riuscita
            }
            Err(err) => {
                client.connected.store(false, Ordering::SeqCst);
                client.clear_pending("Impossibile connettersi");
                let _ = status_tx.send(false).await;
                tracing::warn!("[VPS] Impossibile connettersi: {}. Riprovo tra {:?}...", err, reconnect_delay);
            }
        }

        sleep(reconnect_delay).await;
        reconnect_delay = (reconnect_delay * 2).min(Duration::from_secs(60));
    }
}

async fn handle_incoming_text(
    client: &Arc<VpsClient>,
    config: &Config,
    text: &str,
    status_tx: &mpsc::Sender<bool>,
) {
    tracing::debug!("[VPS] RX: {}", text);

    match serde_json::from_str::<IncomingVpsMessage>(text) {
        Ok(IncomingVpsMessage::REGISTERED { gym_id }) => {
            client.connected.store(true, Ordering::SeqCst);
            tracing::info!("[VPS] Bridge registrato con successo per la palestra {:?}", gym_id);
            let _ = status_tx.send(true).await;

            // Richiedi subito la sincronizzazione dell'anagrafica tessere
            client.request_cards_sync().await;
        }
        Ok(IncomingVpsMessage::CARDS_SYNC { cards }) => {
            let total = cards.len();
            tracing::info!("[VPS] Ricevute {} tessere dal server per sincronizzazione locale", total);
            let now = chrono::Utc::now().timestamp();
            let converted: Vec<Card> = cards
                .into_iter()
                .map(|c| {
                    let expires_at = c
                        .subscription_expires
                        .as_deref()
                        .and_then(parse_expiration_timestamp);
                    Card {
                        tag_uid: c.tag_uid,
                        member_id: c.member_id,
                        member_name: c.member_name,
                        member_photo_url: c.member_photo_url,
                        subscription_expires_at: expires_at,
                        access_allowed: c.access_allowed,
                        synced_at: now,
                    }
                })
                .collect();

            match client.db.upsert_cards_batch(&converted) {
                Ok(count) => {
                    tracing::info!(
                        "[VPS] Cache locale aggiornata: {} tessere salvate con successo.",
                        count
                    );
                }
                Err(e) => {
                    tracing::error!("[VPS] Errore salvataggio tessere nel DB locale: {}", e);
                }
            }
        }
        Ok(IncomingVpsMessage::PONG) => {
            tracing::trace!("[VPS] Ricevuto PONG applicativo");
        }
        Ok(IncomingVpsMessage::SCAN_RESULT {
            request_id,
            result,
            flat_result,
        }) => {
            let res_data = result.or(flat_result).unwrap_or(ScanResultData {
                granted: false,
                command: Some("DENY".to_string()),
                message: Some("Risultato non valorizzato".to_string()),
                relay_seconds: None,
                member_id: None,
                member_name: None,
                member_photo_url: None,
                subscription_expires: None,
            });

            if let Some(sender) = client.pending.lock().remove(&request_id) {
                let _ = sender.send(res_data);
            }
        }
        Ok(IncomingVpsMessage::OPEN_DOOR {
            command_id,
            relay_seconds,
        }) => {
            let seconds = relay_seconds.unwrap_or(config.door.default_open_seconds);
            let cid = command_id.unwrap_or_default();
            tracing::info!(
                "[VPS] Comando OPEN_DOOR ricevuto (relay {}s, cid={})",
                seconds,
                cid
            );

            let door_cfg = config.door.clone();
            let client_clone = client.clone();
            tokio::spawn(async move {
                let res = door::open_door(
                    &door_cfg.host,
                    door_cfg.port,
                    seconds,
                    door_cfg.connect_timeout_ms,
                    door_cfg.read_timeout_ms,
                )
                .await;

                match res {
                    Ok(_) => {
                        client_clone.send_command_result(cid, true, None).await;
                    }
                    Err(e) => {
                        let err_msg = e.to_string();
                        tracing::error!("[DOOR] Errore esecuzione OPEN_DOOR: {}", err_msg);
                        client_clone
                            .send_command_result(cid, false, Some(err_msg))
                            .await;
                    }
                }
            });
        }
        Ok(IncomingVpsMessage::OTHER) => {
            tracing::debug!("[VPS] Messaggio non gestito o sconosciuto: {}", text);
        }
        Err(err) => {
            tracing::warn!("[VPS] Parsing messaggio fallito: {} (Raw: {})", err, text);
        }
    }
}

pub fn parse_expiration_timestamp(exp_str: &str) -> Option<i64> {
    let trimmed = exp_str.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Unix timestamp in secondi
    if let Ok(ts) = trimmed.parse::<i64>() {
        return Some(ts);
    }
    // Formato RFC 3339 / ISO 8601 (es. "2026-12-31T23:59:59Z" o con timezone)
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.timestamp());
    }
    // Formato data "YYYY-MM-DD"
    if let Ok(d) = chrono::NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        return Some(d.and_hms_opt(23, 59, 59)?.and_utc().timestamp());
    }
    // Formato data italiana "DD/MM/YYYY"
    if let Ok(d) = chrono::NaiveDate::parse_from_str(trimmed, "%d/%m/%Y") {
        return Some(d.and_hms_opt(23, 59, 59)?.and_utc().timestamp());
    }
    None
}
