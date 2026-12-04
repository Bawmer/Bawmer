//! Account page (master spec §3.10): sign-in / account creation (two-step
//! code when needed), plan and renewal, 30-day trial, upgrade, devices,
//! plan comparison, grace/expiry banners and the cloud/telemetry switches.
//!
//! Every action goes to the service, which holds the session; requests run
//! on a background thread so the window never blocks on the network.

use super::{card, pill, primary, secondary, App};
use crate::client::{lock, Client};
use crate::theme::Palette;
use eframe::egui::{self, RichText};
use ss_ipc::{AccountAction, AccountInfo, Request};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Shared {
    info: Option<AccountInfo>,
    busy: bool,
    message: Option<(bool, String)>,
    fetched: Option<Instant>,
}

/// Page state.
#[derive(Default)]
pub struct AccountForm {
    shared: Arc<Mutex<Shared>>,
    email: String,
    password: String,
    totp: String,
    register: bool,
}

impl AccountForm {
    fn run(&self, client: &Client, action: AccountAction) {
        {
            let mut s = lock(&self.shared);
            if s.busy {
                return;
            }
            s.busy = true;
            if !matches!(action, AccountAction::Status) {
                s.message = None;
            }
        }
        let shared = self.shared.clone();
        let client = client.clone();
        let quiet = matches!(action, AccountAction::Status);
        std::thread::spawn(move || {
            let r = client.call(&Request::Account { action });
            let mut s = lock(&shared);
            s.busy = false;
            s.fetched = Some(Instant::now());
            match r {
                Ok(r) => {
                    if let Some(i) = r.account {
                        s.info = Some(i);
                    }
                    if !quiet || !r.ok {
                        s.message = r.message.map(|m| (r.ok, m));
                    }
                }
                Err(e) => s.message = Some((false, e.to_string())),
            }
        });
    }
}

fn price(cents: u32, cur: &str) -> String {
    let sym = if cur == "EUR" { "€" } else { cur };
    format!("{}.{:02} {sym}", cents / 100, cents % 100)
}

impl App {
    pub(super) fn account(&mut self, ui: &mut egui::Ui, p: Palette) {
        let due = lock(&self.af.shared)
            .fetched
            .is_none_or(|t| t.elapsed() > Duration::from_secs(30));
        if due {
            self.af.run(&self.client, AccountAction::Status);
        }
        let (info, busy, message) = {
            let s = lock(&self.af.shared);
            (s.info.clone(), s.busy, s.message.clone())
        };
        ui.label(RichText::new(self.tr("ac.title")).size(22.0).strong());
        ui.add_space(6.0);
        if let Some((ok, m)) = &message {
            ui.label(RichText::new(m).color(if *ok { p.ok } else { p.danger }));
        }
        if busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(self.tr("ac.working")).color(p.muted));
            });
        }
        let Some(info) = info else {
            return;
        };
        self.account_banner(ui, p, &info);
        if info.server.is_none() {
            card(ui, p, |ui| {
                ui.label(RichText::new(self.tr("ac.no_server")).color(p.muted));
                ui.monospace("ssctl account server https://…");
            });
        } else if info.signed_in {
            self.account_plan(ui, p, &info);
            self.account_devices(ui, p, &info);
        } else {
            self.account_sign_in(ui, p, &info);
        }
        self.account_compare(ui, p, &info);
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("ac.privacy")).size(16.0).strong());
            let mut cloud = info.cloud;
            if ui.checkbox(&mut cloud, self.tr("ac.cloud")).changed() {
                self.af
                    .run(&self.client, AccountAction::Cloud { on: cloud });
            }
            ui.label(
                RichText::new(self.tr("ac.cloud_help"))
                    .small()
                    .color(p.muted),
            );
            let mut tel = info.telemetry;
            if ui.checkbox(&mut tel, self.tr("ac.telemetry")).changed() {
                self.af
                    .run(&self.client, AccountAction::Telemetry { on: tel });
            }
            ui.label(
                RichText::new(self.tr("ac.telemetry_help"))
                    .small()
                    .color(p.muted),
            );
        });
    }

    fn account_banner(&self, ui: &mut egui::Ui, p: Palette, info: &AccountInfo) {
        let text = match (info.notice.as_deref(), info.grace_days_left) {
            (Some("trial_ended"), _) => Some((self.tr("ac.n.trial_ended").to_owned(), p.warn)),
            (Some("subscription_expired"), _) => {
                Some((self.tr("ac.n.expired").to_owned(), p.danger))
            }
            (Some("verification_required"), _) => {
                Some((self.tr("ac.n.verify").to_owned(), p.danger))
            }
            (_, Some(d)) => Some((self.tr("ac.n.grace").replace("{n}", &d.to_string()), p.warn)),
            _ => None,
        };
        if let Some((t, c)) = text {
            card(ui, p, |ui| {
                ui.label(RichText::new(t).color(c).strong());
            });
        }
    }

    fn account_sign_in(&mut self, ui: &mut egui::Ui, p: Palette, info: &AccountInfo) {
        let err = info.error.clone();
        let mut act = None;
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(!self.af.register, self.tr("ac.sign_in"))
                    .clicked()
                {
                    self.af.register = false;
                }
                if ui
                    .selectable_label(self.af.register, self.tr("ac.create"))
                    .clicked()
                {
                    self.af.register = true;
                }
            });
            ui.add_space(6.0);
            egui::Grid::new("ac_form")
                .num_columns(2)
                .spacing([10.0, 8.0])
                .show(ui, |ui| {
                    ui.label(self.tr("ac.email"));
                    ui.add(egui::TextEdit::singleline(&mut self.af.email).desired_width(260.0));
                    ui.end_row();
                    ui.label(self.tr("ac.password"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.af.password)
                            .password(true)
                            .desired_width(260.0),
                    );
                    ui.end_row();
                    if err.as_deref() == Some("totp_required")
                        || err.as_deref() == Some("invalid_totp")
                        || !self.af.totp.is_empty()
                    {
                        ui.label(self.tr("ac.totp"));
                        ui.add(egui::TextEdit::singleline(&mut self.af.totp).desired_width(120.0));
                        ui.end_row();
                    }
                });
            ui.label(
                RichText::new(self.tr("ac.zero_knowledge"))
                    .small()
                    .color(p.muted),
            );
            if self.af.register
                && !self.af.password.is_empty()
                && self.af.password.chars().count() < 10
            {
                ui.label(RichText::new(self.tr("ac.pw_short")).small().color(p.warn));
            }
            let label = if self.af.register {
                self.tr("ac.create")
            } else {
                self.tr("ac.sign_in")
            };
            let ready = !self.af.email.trim().is_empty()
                && (!self.af.register || self.af.password.chars().count() >= 10)
                && !self.af.password.is_empty();
            if ui
                .add_enabled_ui(ready, |ui| primary(ui, p, label))
                .inner
                .clicked()
            {
                act = Some(None);
            }
            if err.as_deref() == Some("device_limit") {
                ui.add_space(8.0);
                ui.label(RichText::new(self.tr("ac.limit")).color(p.warn));
                for d in &info.devices {
                    ui.horizontal(|ui| {
                        ui.label(format!("{} · {} · {}", d.name, d.platform, d.last_seen_day));
                        if secondary(ui, p, self.tr("ac.replace")).clicked() {
                            act = Some(Some(d.id));
                        }
                    });
                }
            }
        });
        if let Some(replace_device) = act {
            let action = AccountAction::SignIn {
                email: self.af.email.trim().to_owned(),
                password: std::mem::take(&mut self.af.password),
                register: self.af.register,
                totp: Some(std::mem::take(&mut self.af.totp)).filter(|t| !t.trim().is_empty()),
                replace_device,
            };
            // Keep the password for a second step (code or device choice) only.
            if let AccountAction::SignIn { password, .. } = &action {
                self.af.password.clone_from(password);
            }
            self.af.run(&self.client, action);
        }
        if info.signed_in {
            self.af.password.clear();
        }
    }

    fn account_plan(&mut self, ui: &mut egui::Ui, p: Palette, info: &AccountInfo) {
        self.af.password.clear();
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(info.email.clone().unwrap_or_default())
                        .size(16.0)
                        .strong(),
                );
                let (k, c) = match info.tier.as_str() {
                    "premium" => ("ac.tier.premium", p.ok),
                    "trial" => ("ac.tier.trial", p.brand),
                    _ => ("ac.tier.free", p.muted),
                };
                pill(ui, self.tr(k), c);
                if info.totp_enabled {
                    pill(ui, self.tr("ac.2fa_on"), p.ok);
                }
            });
            if info.plan == "lifetime" {
                ui.label(self.tr("ac.lifetime_note"));
            }
            if let Some(u) = info.until.filter(|_| info.plan != "free") {
                let key = if info.plan == "trial" {
                    "ac.trial_until"
                } else if info.renews == Some(false) {
                    "ac.ends"
                } else {
                    "ac.renews"
                };
                ui.label(format!("{} {}", self.tr(key), super::fmt_time(u)));
            }
            if let Some(t) = info.last_refresh {
                ui.label(
                    RichText::new(format!("{} {}", self.tr("ac.verified"), super::fmt_time(t)))
                        .small()
                        .color(p.muted),
                );
            }
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if info.trial_available && primary(ui, p, self.tr("ac.start_trial")).clicked() {
                    self.af.run(&self.client, AccountAction::StartTrial);
                }
                if info.tier != "premium" {
                    for plan in info.plans.iter().filter(|x| x.id != "free") {
                        let label = format!(
                            "{} — {}",
                            self.tr(match plan.id.as_str() {
                                "monthly" => "ac.monthly",
                                "lifetime" => "ac.lifetime",
                                _ => "ac.yearly",
                            }),
                            price(plan.price, &plan.currency)
                        );
                        if secondary(ui, p, &label).clicked() {
                            self.af.run(
                                &self.client,
                                AccountAction::Checkout {
                                    plan: plan.id.clone(),
                                },
                            );
                        }
                    }
                }
                match info.renews {
                    Some(true) if secondary(ui, p, self.tr("ac.cancel")).clicked() => {
                        self.af
                            .run(&self.client, AccountAction::Renewal { renew: false });
                    }
                    Some(false) if secondary(ui, p, self.tr("ac.resume")).clicked() => {
                        self.af
                            .run(&self.client, AccountAction::Renewal { renew: true });
                    }
                    _ => {}
                }
                if secondary(ui, p, self.tr("ac.refresh")).clicked() {
                    self.af.run(&self.client, AccountAction::Refresh);
                }
                if secondary(ui, p, self.tr("ac.sign_out")).clicked() {
                    self.af.run(&self.client, AccountAction::SignOut);
                }
            });
            if let Some(url) = &info.checkout_url {
                ui.add_space(6.0);
                ui.label(self.tr("ac.checkout"));
                if ui.hyperlink_to(self.tr("ac.open_checkout"), url).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
            }
        });
    }

    fn account_devices(&self, ui: &mut egui::Ui, p: Palette, info: &AccountInfo) {
        card(ui, p, |ui| {
            ui.label(
                RichText::new(format!(
                    "{} ({} / {})",
                    self.tr("ac.devices"),
                    info.devices.len(),
                    info.device_limit
                ))
                .size(16.0)
                .strong(),
            );
            for d in &info.devices {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&d.name).strong());
                    ui.label(
                        RichText::new(format!(
                            "{} · {} {}",
                            d.platform,
                            self.tr("ac.seen"),
                            d.last_seen_day
                        ))
                        .color(p.muted),
                    );
                    if d.current {
                        pill(ui, self.tr("ac.this_device"), p.brand);
                    } else if secondary(ui, p, self.tr("ac.remove")).clicked() {
                        self.af
                            .run(&self.client, AccountAction::RemoveDevice { id: d.id });
                    }
                });
            }
            if !info.totp_enabled {
                ui.label(RichText::new(self.tr("ac.2fa_hint")).small().color(p.muted));
            }
        });
    }

    fn account_compare(&self, ui: &mut egui::Ui, p: Palette, info: &AccountInfo) {
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("ac.compare")).size(16.0).strong());
            let yearly = info.plans.iter().find(|x| x.id == "yearly");
            egui::Grid::new("ac_compare")
                .num_columns(3)
                .striped(true)
                .spacing([24.0, 6.0])
                .show(ui, |ui| {
                    ui.label("");
                    ui.label(RichText::new(self.tr("ac.tier.free")).strong());
                    ui.label(RichText::new(self.tr("ac.tier.premium")).strong());
                    ui.end_row();
                    let yes = RichText::new("✔").color(p.ok);
                    let no = RichText::new("—").color(p.muted);
                    for (key, free) in [
                        ("ac.f.av", true),
                        ("ac.f.web", true),
                        ("ac.f.vpn", false),
                        ("ac.f.firewall", false),
                        ("ac.f.ransomware", false),
                        ("ac.f.passwords", false),
                        ("ac.f.breach", false),
                        ("ac.f.cleanup", false),
                        ("ac.f.bank", false),
                    ] {
                        ui.label(self.tr(key));
                        ui.label(if free { yes.clone() } else { no.clone() });
                        ui.label(yes.clone());
                        ui.end_row();
                    }
                    ui.label(self.tr("ac.f.vpn_data"));
                    ui.label("500 MB");
                    ui.label(self.tr("ac.unlimited"));
                    ui.end_row();
                    ui.label(self.tr("ac.f.devices"));
                    ui.label("1");
                    ui.label(yearly.map_or_else(|| "10".to_owned(), |y| y.devices.to_string()));
                    ui.end_row();
                    ui.label(self.tr("ac.f.price"));
                    ui.label(price(0, "EUR"));
                    ui.label(yearly.map_or_else(String::new, |y| {
                        format!("{} / {}", price(y.price, &y.currency), self.tr("ac.year"))
                    }));
                    ui.end_row();
                });
            ui.label(
                RichText::new(self.tr("ac.trial_note"))
                    .small()
                    .color(p.muted),
            );
        });
    }
}
