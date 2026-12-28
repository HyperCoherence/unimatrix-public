//! Runs the Task Hub as the Windows service `UniMatrixHub`, which the installer
//! sets up. Its settings are in `hub.env` in `%ProgramData%\UniMatrix\Hub`
//! unless `--config` names another file, and the database and the log
//! (`hub.log`) are kept beside it.

use anyhow::Context;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::sync::Notify;
use windows_service::{
    define_windows_service,
    service::{ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType},
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
};

const NAME: &str = "UniMatrixHub";
static CONFIG: OnceLock<PathBuf> = OnceLock::new();

pub fn run(config: Option<PathBuf>) -> anyhow::Result<()> {
    let config = config.unwrap_or_else(|| {
        let data = std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into());
        PathBuf::from(data).join("UniMatrix").join("Hub").join("hub.env")
    });
    let _ = CONFIG.set(config);
    service_dispatcher::start(NAME, ffi_service_main)
        .context("`service` runs only as the Windows service the installer sets up")
}

define_windows_service!(ffi_service_main, service_main);

fn service_main(_arguments: Vec<OsString>) {
    let Some(config) = CONFIG.get() else { return };
    let stop = Arc::new(Notify::new());
    let stopping = stop.clone();
    let Ok(status) = service_control_handler::register(NAME, move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            stopping.notify_one();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    }) else {
        return;
    };
    let report = |state, controls_accepted, exit_code| {
        let _ = status.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted,
            exit_code,
            checkpoint: 0,
            wait_hint: Duration::default(),
            process_id: None,
        });
    };
    report(ServiceState::Running, ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN, ServiceExitCode::Win32(0));
    let exit = match serve(config, &stop) {
        Ok(()) => ServiceExitCode::Win32(0),
        Err(error) => {
            tracing::error!("the Task Hub stopped: {error:#}");
            // Windows starts it again, as the installer asks it to.
            ServiceExitCode::ServiceSpecific(1)
        }
    };
    report(ServiceState::Stopped, ServiceControlAccept::empty(), exit);
}

fn serve(config: &Path, stop: &Notify) -> anyhow::Result<()> {
    crate::log_to(Some(&config.with_file_name("hub.log")))?;
    let settings = crate::Settings::load(Some(config))?;
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async {
        tokio::select! {
            result = crate::run(settings) => result,
            () = stop.notified() => {
                tracing::info!("the Task Hub was stopped");
                Ok(())
            }
        }
    })
}
