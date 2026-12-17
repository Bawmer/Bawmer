//! `ssd` — SecureShield service.
//!
//! ```text
//! ssd run     [--data-dir DIR] [--instance NAME]   console mode (Ctrl-C stops)
//! ssd service [--data-dir DIR]                     started by the Windows SCM
//! ```
//!
//! The installer registers `ssd.exe service` as the auto-start Windows service
//! `SecureShield` running as `LocalSystem`, with restart-on-failure recovery.

mod account;
mod breach;
mod log;
mod protect;
mod service;
mod sysclean;
mod vpn;
mod web;

use std::path::PathBuf;
use std::process::ExitCode;

/// Windows service name.
pub const SERVICE_NAME: &str = "SecureShield";

struct Args {
    mode: String,
    data_dir: PathBuf,
    instance: String,
    dns_listen: Option<std::net::SocketAddr>,
}

fn parse_args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let mode = it.next().ok_or(
        "usage: ssd run|service [--data-dir DIR] [--instance NAME] [--dns-listen ADDR:PORT]",
    )?;
    let mut data_dir = ss_agent::default_data_dir();
    let mut instance = "default".to_owned();
    let mut dns_listen = None;
    while let Some(a) = it.next() {
        match a.as_str() {
            "--data-dir" => data_dir = PathBuf::from(it.next().ok_or("--data-dir needs a value")?),
            "--instance" => instance = it.next().ok_or("--instance needs a value")?,
            "--dns-listen" => {
                let v = it.next().ok_or("--dns-listen needs a value")?;
                dns_listen = Some(v.parse().map_err(|_| format!("bad --dns-listen {v}"))?);
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(Args {
        mode,
        data_dir,
        instance,
        dns_listen,
    })
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    match args.mode.as_str() {
        "run" => run_console(&args),
        #[cfg(windows)]
        "service" => {
            winsvc::set_args(args);
            match winsvc::dispatch() {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("not started by the service control manager: {e}");
                    ExitCode::from(1)
                }
            }
        }
        other => {
            eprintln!(
                "unknown mode {other} (expected run{})",
                if cfg!(windows) { "|service" } else { "" }
            );
            ExitCode::from(2)
        }
    }
}

fn config(args: &Args) -> service::Config {
    let mut cfg = service::Config::new(args.data_dir.clone());
    cfg.instance.clone_from(&args.instance);
    if let Some(l) = args.dns_listen {
        // A non-standard port cannot serve the system resolver.
        cfg.dns.apply_os &= l.port() == 53;
        cfg.dns.listen = l;
    }
    cfg
}

fn run_console(args: &Args) -> ExitCode {
    log::init(&args.data_dir, true);
    let handle = match service::start(&config(args)) {
        Ok(h) => h,
        Err(e) => {
            log::error(&e);
            return ExitCode::from(1);
        }
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = ctrlc::set_handler(move || {
        let _ = tx.send(());
    });
    let _ = rx.recv();
    handle.shutdown();
    ExitCode::SUCCESS
}

#[cfg(windows)]
mod winsvc {
    use super::{config, log, service, Args, SERVICE_NAME};
    use std::ffi::OsString;
    use std::sync::{mpsc, Mutex};
    use std::time::Duration;
    use windows_service::service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::{define_windows_service, service_dispatcher};

    static ARGS: Mutex<Option<Args>> = Mutex::new(None);

    pub fn set_args(a: Args) {
        *ARGS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(a);
    }

    define_windows_service!(ffi_service_main, service_main);

    pub fn dispatch() -> windows_service::Result<()> {
        service_dispatcher::start(SERVICE_NAME, ffi_service_main)
    }

    fn status(state: ServiceState, accept: ServiceControlAccept, exit: u32) -> ServiceStatus {
        ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: accept,
            exit_code: if exit == 0 {
                ServiceExitCode::Win32(0)
            } else {
                ServiceExitCode::ServiceSpecific(exit)
            },
            checkpoint: 0,
            wait_hint: Duration::from_secs(30),
            process_id: None,
        }
    }

    #[allow(clippy::needless_pass_by_value)] // signature fixed by define_windows_service!
    fn service_main(_argv: Vec<OsString>) {
        let Some(args) = ARGS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        else {
            return;
        };
        log::init(&args.data_dir, false);
        if let Err(e) = run(&args) {
            log::error(&format!("service error: {e}"));
        }
    }

    fn run(args: &Args) -> windows_service::Result<()> {
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let handler = move |ev| match ev {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                let _ = stop_tx.send(());
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        };
        let h = service_control_handler::register(SERVICE_NAME, handler)?;
        h.set_service_status(status(
            ServiceState::StartPending,
            ServiceControlAccept::empty(),
            0,
        ))?;
        match service::start(&config(args)) {
            Ok(handle) => {
                h.set_service_status(status(
                    ServiceState::Running,
                    ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
                    0,
                ))?;
                let _ = stop_rx.recv();
                h.set_service_status(status(
                    ServiceState::StopPending,
                    ServiceControlAccept::empty(),
                    0,
                ))?;
                handle.shutdown();
                h.set_service_status(status(
                    ServiceState::Stopped,
                    ServiceControlAccept::empty(),
                    0,
                ))?;
            }
            Err(e) => {
                log::error(&format!("start failed: {e}"));
                // Non-zero exit makes the SCM apply the recovery actions (restart).
                h.set_service_status(status(
                    ServiceState::Stopped,
                    ServiceControlAccept::empty(),
                    1,
                ))?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
