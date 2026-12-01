use crate::config::Config;
use crate::local::db::LocalDatabase;
use crate::vps::client::VpsClient;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

pub struct SyncManager {
    #[allow(dead_code)]
    config: Config,
    db: LocalDatabase,
    vps_client: Arc<VpsClient>,
}

impl SyncManager {
    pub fn new(config: Config, db: LocalDatabase, vps_client: Arc<VpsClient>) -> Self {
        Self {
            config,
            db,
            vps_client,
        }
    }

    /// Sincronizza le scansioni memorizzate in locale quando la VPS era offline
    pub async fn sync_offline_scans(&self) -> u32 {
        if !self.vps_client.is_connected() {
            return 0;
        }

        let unsynced = match self.db.get_unsynced_scans(50) {
            Ok(list) => list,
            Err(e) => {
                tracing::error!("[SYNC] Errore lettura log non sincronizzati: {}", e);
                return 0;
            }
        };

        if unsynced.is_empty() {
            return 0;
        }

        tracing::info!("[SYNC] Inizio sincronizzazione di {} accessi registrati offline...", unsynced.len());

        let mut synced_ids = Vec::new();

        for entry in &unsynced {
            if !self.vps_client.is_connected() {
                tracing::warn!("[SYNC] VPS disconnessa durante la sincronizzazione.");
                break;
            }

            let request_id = Uuid::new_v4().to_string();
            // Notifica la VPS dell'avvenuto accesso offline
            match self.vps_client.send_scan(&request_id, &entry.tag_uid, "offline-sync", Duration::from_secs(5)).await {
                Ok(_) => {
                    if let Some(id) = entry.id {
                        synced_ids.push(id);
                    }
                }
                Err(e) => {
                    tracing::warn!("[SYNC] Errore invio accesso offline (tag: {}): {}. Verrà riprovato.", entry.tag_uid, e);
                    // NON aggiungere a synced_ids — verrà riprovato al prossimo ciclo
                }
            }
        }

        let count = synced_ids.len() as u32;
        if let Err(e) = self.db.mark_scans_synced(&synced_ids) {
            tracing::error!("[SYNC] Errore aggiornamento stato synced su DB: {}", e);
        } else {
            tracing::info!("[SYNC] Sincronizzati con successo {} accessi offline.", count);
        }

        count
    }
}
