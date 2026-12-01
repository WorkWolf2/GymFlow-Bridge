use anyhow::Result;
use gymflow_bridge::run_bridge;
use std::env;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

fn init_tracing() {
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info".into()),
        )
        .with(tracing_subscriber::fmt::layer().with_target(false))
        .init();
}

fn main() -> Result<()> {
    let args: Vec<String> = env::args().collect();

    #[cfg(windows)]
    if args.iter().any(|arg| arg == "--service") {
        return match gymflow_bridge::service::windows::start_service() {
            Ok(_) => Ok(()),
            Err(e) => {
                eprintln!("Errore avvio servizio Windows: {:?}", e);
                Err(anyhow::anyhow!("Errore servizio Windows: {:?}", e))
            }
        };
    }

    // Modalità standalone / console interattiva
    init_tracing();

    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        run_bridge(async {
            if let Err(e) = tokio::signal::ctrl_c().await {
                tracing::error!("Errore cattura segnale Ctrl+C: {}", e);
            }
        })
        .await
    })
}
