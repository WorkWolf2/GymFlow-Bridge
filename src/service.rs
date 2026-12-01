#[cfg(windows)]
pub mod windows {
    use std::ffi::OsString;
    use std::sync::mpsc;
    use std::time::Duration;
    use windows_service::{
        define_windows_service,
        service::{
            ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
            ServiceType,
        },
        service_control_handler::{self, ServiceControlHandlerResult},
        service_dispatcher,
    };

    pub const SERVICE_NAME: &str = "GymFlowBridge";

    define_windows_service!(ffi_service_main, bridge_service_main);

    pub fn start_service() -> Result<(), windows_service::Error> {
        service_dispatcher::start(SERVICE_NAME, ffi_service_main)
    }

    fn bridge_service_main(_arguments: Vec<OsString>) {
        if let Err(e) = run_service() {
            tracing::error!("[SERVICE] Errore esecuzione servizio Windows: {:?}", e);
        }
    }

    fn run_service() -> Result<(), Box<dyn std::error::Error>> {
        let (shutdown_tx, shutdown_rx) = mpsc::channel();

        let event_handler = move |control_event| -> ServiceControlHandlerResult {
            match control_event {
                ServiceControl::Stop | ServiceControl::Shutdown => {
                    let _ = shutdown_tx.send(());
                    ServiceControlHandlerResult::NoError
                }
                ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
                _ => ServiceControlHandlerResult::NotImplemented,
            }
        };

        let status_handle = service_control_handler::register(SERVICE_NAME, event_handler)?;

        // Comunica a Windows che il servizio è in fase di avvio
        status_handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: ServiceState::StartPending,
            controls_accepted: ServiceControlAccept::empty(),
            exit_code: ServiceExitCode::NO_ERROR,
            checkpoint: 1,
            wait_hint: Duration::from_secs(10),
            process_id: None,
        })?;

        // Crea runtime tokio per il bridge
        let rt = tokio::runtime::Runtime::new()?;

        // Comunica a Windows che il servizio è in esecuzione
        status_handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: ServiceState::Running,
            controls_accepted: ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
            exit_code: ServiceExitCode::NO_ERROR,
            checkpoint: 0,
            wait_hint: Duration::default(),
            process_id: None,
        })?;

        let (tokio_stop_tx, tokio_stop_rx) = tokio::sync::oneshot::channel::<()>();

        // Avvia il bridge nel runtime tokio
        rt.spawn(async move {
            if let Err(e) = crate::run_bridge(async {
                let _ = tokio_stop_rx.await;
            }).await {
                tracing::error!("[SERVICE] Errore nel bridge: {:?}", e);
            }
        });

        // Attendi segnale di stop da Windows SCM
        let _ = shutdown_rx.recv();

        // Notifica a Windows che il servizio si sta arrestando
        let _ = status_handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: ServiceState::StopPending,
            controls_accepted: ServiceControlAccept::empty(),
            exit_code: ServiceExitCode::NO_ERROR,
            checkpoint: 2,
            wait_hint: Duration::from_secs(10),
            process_id: None,
        });

        let _ = tokio_stop_tx.send(());
        rt.shutdown_timeout(Duration::from_secs(5));

        // Servizio arrestato
        let _ = status_handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: ServiceState::Stopped,
            controls_accepted: ServiceControlAccept::empty(),
            exit_code: ServiceExitCode::NO_ERROR,
            checkpoint: 0,
            wait_hint: Duration::default(),
            process_id: None,
        });

        Ok(())
    }
}
