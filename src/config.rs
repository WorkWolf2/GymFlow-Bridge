use serde::Deserialize;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub vps: VpsConfig,
    #[serde(default)]
    pub door: DoorConfig,
    #[serde(default)]
    pub local: LocalConfig,
    #[serde(default)]
    pub fallback: FallbackConfig,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VpsConfig {
    #[serde(default = "default_vps_url")]
    pub url: String,
    #[serde(default = "default_bridge_key")]
    pub bridge_key: String,
    #[serde(default = "default_gym_id")]
    pub gym_id: String,
    #[serde(default = "default_device_id")]
    pub device_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DoorConfig {
    #[serde(default = "default_door_host")]
    pub host: String,
    #[serde(default = "default_door_port")]
    pub port: u16,
    #[serde(default = "default_door_seconds")]
    pub default_open_seconds: u8,
    #[serde(default = "default_connect_timeout_ms")]
    pub connect_timeout_ms: u64,
    #[serde(default = "default_read_timeout_ms")]
    pub read_timeout_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LocalConfig {
    #[serde(default = "default_http_port")]
    pub http_port: u16,
    #[serde(default = "default_nfc_port")]
    pub nfc_event_port: u16,
    #[serde(default = "default_electron_port")]
    pub electron_ws_port: u16,
    #[serde(default = "default_db_path")]
    pub db_path: String,
    #[serde(default = "default_dedup_seconds")]
    pub scan_dedup_seconds: u64,
    #[serde(default = "default_flush_ms")]
    pub startup_buffer_flush_ms: u64,
    /// Token opzionale per proteggere le API HTTP locali (header X-Bridge-Token)
    #[serde(default)]
    pub api_token: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FallbackConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub check_expiry: bool,
    #[serde(default = "default_sync_interval")]
    pub sync_interval_seconds: u64,
}

fn default_sync_interval() -> u64 {
    300
}

fn default_vps_url() -> String {
    "https://app.legionrende.it".to_string()
}
fn default_bridge_key() -> String {
    // Nessun default: deve essere impostata in config.toml → [vps] bridge_key = "..."
    String::new()
}
fn default_gym_id() -> String {
    "00000000-0000-0000-0000-000000000001".to_string()
}
fn default_device_id() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "gymflow-bridge-pc".to_string())
}
fn default_door_host() -> String {
    "169.254.40.235".to_string()
}
fn default_door_port() -> u16 {
    2167
}
fn default_door_seconds() -> u8 {
    3
}
fn default_connect_timeout_ms() -> u64 {
    2000
}
fn default_read_timeout_ms() -> u64 {
    1500
}
fn default_http_port() -> u16 {
    8787
}
fn default_nfc_port() -> u16 {
    2168
}
fn default_electron_port() -> u16 {
    8788
}
fn default_db_path() -> String {
    "./bridge.db".to_string()
}
fn default_dedup_seconds() -> u64 {
    5
}
fn default_flush_ms() -> u64 {
    2000
}
fn default_true() -> bool {
    true
}

impl Default for VpsConfig {
    fn default() -> Self {
        Self {
            url: default_vps_url(),
            bridge_key: default_bridge_key(),
            gym_id: default_gym_id(),
            device_id: default_device_id(),
        }
    }
}

impl Default for DoorConfig {
    fn default() -> Self {
        Self {
            host: default_door_host(),
            port: default_door_port(),
            default_open_seconds: default_door_seconds(),
            connect_timeout_ms: default_connect_timeout_ms(),
            read_timeout_ms: default_read_timeout_ms(),
        }
    }
}

impl Default for LocalConfig {
    fn default() -> Self {
        Self {
            http_port: default_http_port(),
            nfc_event_port: default_nfc_port(),
            electron_ws_port: default_electron_port(),
            db_path: default_db_path(),
            scan_dedup_seconds: default_dedup_seconds(),
            startup_buffer_flush_ms: default_flush_ms(),
            api_token: None,
        }
    }
}

impl Default for FallbackConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            check_expiry: true,
            sync_interval_seconds: default_sync_interval(),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            vps: VpsConfig::default(),
            door: DoorConfig::default(),
            local: LocalConfig::default(),
            fallback: FallbackConfig::default(),
        }
    }
}

impl Config {
    pub fn load<P: AsRef<Path>>(path: P) -> Self {
        if let Ok(content) = fs::read_to_string(&path) {
            match toml::from_str(&content) {
                Ok(cfg) => {
                    tracing::info!("Configurazione caricata da {}", path.as_ref().display());
                    Self::validate(cfg)
                }
                Err(err) => {
                    tracing::warn!("Errore nel parsing del config.toml: {}. Uso valori predefiniti.", err);
                    Self::validate(Config::default())
                }
            }
        } else {
            tracing::info!("File config non trovato ({}), uso configurazione default.", path.as_ref().display());
            Self::validate(Config::default())
        }
    }

    fn validate(cfg: Config) -> Config {
        if cfg.vps.bridge_key.is_empty() {
            panic!(
                "\n\n[CONFIG] ⛔ 'bridge_key' non configurata!\n\
                 Aggiungi nel config.toml:\n\
                 [vps]\n\
                 bridge_key = \"la-tua-chiave-segreta\"\n"
            );
        }
        cfg
    }

    pub fn ws_url(&self) -> String {
        let base = self.vps.url.trim_end_matches('/');
        let base_ws = if base.starts_with("https://") {
            base.replacen("https://", "wss://", 1)
        } else if base.starts_with("http://") {
            base.replacen("http://", "ws://", 1)
        } else {
            format!("wss://{}", base)
        };
        format!("{}/access-bridge", base_ws)
    }
}
