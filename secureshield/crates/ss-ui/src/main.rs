//! `SecureShield.exe` — the dashboard.
//!
//! ```text
//! secureshield                     open the dashboard
//! secureshield --minimized         start in the tray (autostart at sign-in)
//! secureshield --page quarantine   open on a page (dashboard|protection|quarantine|history|settings)
//! secureshield --theme light|dark --lang en|de
//! secureshield --self-test FILE    headless: query the service over the user channel, write
//!                                  the status JSON to FILE, exit 0 if reachable (CI)
//! ```
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
// Drawing code: hex colour literals, short geometry names (p, c, r) and
// pixel/float conversions are idiomatic here; the rest of the pedantic set stays on.
#![allow(
    clippy::unreadable_literal,
    clippy::many_single_char_names,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::too_many_lines
)]

mod app;
mod client;
mod i18n;
mod icon;
mod model;
mod notify;
mod theme;
#[cfg(windows)]
mod tray;

use eframe::egui;
use std::process::ExitCode;
use std::sync::Arc;

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if let Some(out) = arg_value(&args, "--self-test") {
        return self_test(&out);
    }
    let Some(_lock) = single_instance() else {
        return ExitCode::SUCCESS; // another dashboard is already running
    };
    let page = match arg_value(&args, "--page").as_deref() {
        Some("protection") => app::Page::Protection,
        Some("quarantine") => app::Page::Quarantine,
        Some("history") => app::Page::History,
        Some("settings") => app::Page::Settings,
        _ => app::Page::Dashboard,
    };
    let minimized = args.iter().any(|a| a == "--minimized");
    let theme = match arg_value(&args, "--theme").as_deref() {
        Some("light") => egui::ThemePreference::Light,
        Some("dark") => egui::ThemePreference::Dark,
        _ => egui::ThemePreference::System,
    };
    let lang_override = match arg_value(&args, "--lang").as_deref() {
        Some("de") => Some(i18n::Lang::De),
        Some("en") => Some(i18n::Lang::En),
        _ => None,
    };
    let icon = egui::IconData {
        rgba: icon::shield_rgba(64, [0x18, 0x58, 0xD6]),
        width: 64,
        height: 64,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("SecureShield")
            .with_inner_size([1060.0, 720.0])
            .with_min_inner_size([780.0, 540.0])
            .with_icon(Arc::new(icon)),
        ..Default::default()
    };
    let client = client::Client::new();
    let notifier = Arc::new(notify::Notifier::default());
    let lang = lang_override.unwrap_or_else(i18n::Lang::detect);
    let res = eframe::run_native(
        "SecureShield",
        options,
        Box::new(move |cc| {
            // Notifications from the poller thread.
            let n = notifier.clone();
            let c2 = client.clone();
            client.spawn_poller(move |snap| {
                n.check(&snap.threats, lang, true);
                let _ = &c2;
            });
            Ok(Box::new(app::App::new(
                cc,
                client,
                app::Start {
                    page,
                    minimized,
                    theme,
                    lang,
                },
            )))
        }),
    );
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("SecureShield dashboard: {e}");
            ExitCode::from(1)
        }
    }
}

/// Headless check used by CI and support: can this (unelevated) user reach the
/// service, and what does it report?
fn self_test(out: &str) -> ExitCode {
    let c = client::Client::new();
    let res = c.call(&ss_ipc::Request::Status);
    let (code, text) = match res {
        Ok(r) if r.ok => (
            0,
            format!("{{\"reachable\":true,\"status\":{}}}", ss_ipc_json(&r)),
        ),
        Ok(r) => (
            1,
            format!(
                "{{\"reachable\":true,\"error\":{:?}}}",
                r.message.unwrap_or_default()
            ),
        ),
        Err(e) => (
            1,
            format!("{{\"reachable\":false,\"error\":{:?}}}", e.to_string()),
        ),
    };
    let admin = c.call(&ss_ipc::Request::Pause { minutes: 1 });
    let refused = admin.map_or(true, |r| !r.ok);
    let text =
        text.trim_end_matches('}').to_owned() + &format!(",\"admin_action_refused\":{refused}}}");
    let _ = std::fs::write(out, &text);
    println!("{text}");
    ExitCode::from(code)
}

fn ss_ipc_json(r: &ss_ipc::Response) -> String {
    let mut buf = Vec::new();
    let _ = ss_ipc::write_message(&mut buf, &r.status);
    String::from_utf8_lossy(&buf).trim().to_owned()
}

/// One dashboard per user session: an exclusive lock file.
fn single_instance() -> Option<std::fs::File> {
    let dir = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_RUNTIME_DIR"))
        .map_or_else(std::env::temp_dir, std::path::PathBuf::from)
        .join("SecureShield");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("dashboard.lock");
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(path)
            .ok()
    }
    #[cfg(not(windows))]
    {
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .ok()
    }
}
