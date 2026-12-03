//! `SecureShield.exe` — the dashboard.
//!
//! ```text
//! secureshield                     open the dashboard
//! secureshield --minimized         start in the tray (autostart at sign-in)
//! secureshield --page quarantine   open on a page (dashboard|protection|shield|firewall|vpn|web|passwords|breach|privacy|performance|browser|quarantine|history|account|settings)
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
mod identity;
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
        Some("shield") => app::Page::Shield,
        Some("firewall") => app::Page::Firewall,
        Some("vpn") => app::Page::Vpn,
        Some("web") => app::Page::Web,
        Some("passwords" | "vault") => app::Page::Passwords,
        Some("breach") => app::Page::Breach,
        Some("privacy") => app::Page::Privacy,
        Some("performance" | "cleanup") => app::Page::Performance,
        Some("browser" | "secure-browser") => app::Page::SecureBrowser,
        Some("quarantine") => app::Page::Quarantine,
        Some("history") => app::Page::History,
        Some("account") => app::Page::Account,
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
            let identity = identity::Identity::start(client.clone(), lang);
            Ok(Box::new(app::App::new(
                cc,
                client,
                identity,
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
/// service, what does it report, and is an admin action refused on the user
/// channel? Writes a JSON report to `out`.
fn self_test(out: &str) -> ExitCode {
    let c = client::Client::new();
    let mut report = serde_json::Map::new();
    let code = match c.call(&ss_ipc::Request::Status) {
        Ok(r) if r.ok => {
            report.insert("reachable".into(), true.into());
            report.insert(
                "status".into(),
                serde_json::to_value(&r.status).unwrap_or_default(),
            );
            0
        }
        Ok(r) => {
            report.insert("reachable".into(), true.into());
            report.insert("error".into(), r.message.unwrap_or_default().into());
            1
        }
        Err(e) => {
            report.insert("reachable".into(), false.into());
            report.insert("error".into(), e.to_string().into());
            1
        }
    };
    let refused = c
        .call(&ss_ipc::Request::Pause { minutes: 1 })
        .map_or(true, |r| !r.ok);
    report.insert("admin_action_refused".into(), refused.into());
    let text = serde_json::Value::Object(report).to_string();
    let _ = std::fs::write(out, &text);
    println!("{text}");
    ExitCode::from(code)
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

#[cfg(test)]
mod tests {
    #[test]
    fn self_test_report_is_valid_json_even_without_a_service() {
        let dir = std::env::temp_dir().join(format!("ss-ui-selftest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Point at an empty data dir: the service is unreachable.
        std::env::set_var("SS_DATA_DIR", &dir);
        let out = dir.join("r.json");
        let _ = super::self_test(&out.to_string_lossy());
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
        assert_eq!(v["reachable"], false);
        assert_eq!(v["admin_action_refused"], true);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
