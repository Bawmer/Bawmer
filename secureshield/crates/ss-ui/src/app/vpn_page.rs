//! The VPN page.

use super::{card, fmt_time, human_bytes, pill, primary, secondary, App};
use crate::client::Snapshot;
use crate::i18n::t;
use crate::theme::Palette;
use eframe::egui::{self, RichText};

/// Editable split-tunnel form (filled from the service once).
#[derive(Debug, Default)]
pub struct SplitForm {
    /// 0 = all, 1 = exclude, 2 = include.
    pub mode: u8,
    /// Networks, comma or space separated.
    pub networks: String,
    /// Loaded from the service status.
    pub loaded: bool,
}

/// `a.b.c.d` or `a.b.c.d/len` (the service validates again).
fn is_network(s: &str) -> bool {
    let (ip, len) = s.split_once('/').unwrap_or((s, "32"));
    ip.parse::<std::net::Ipv4Addr>().is_ok() && len.parse::<u8>().is_ok_and(|l| l <= 32)
}

fn parse_networks(s: &str) -> Vec<String> {
    s.split([',', ' ', '\n', ';'])
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_owned)
        .collect()
}

impl App {
    #[allow(clippy::too_many_lines)] // one page, top to bottom
    pub(super) fn vpn(&mut self, ui: &mut egui::Ui, p: Palette, snap: &Snapshot) {
        let Some(st) = snap.status.as_ref() else {
            card(ui, p, |ui| {
                ui.label(RichText::new(self.tr("hero.sub.down")).color(p.muted));
            });
            return;
        };
        let v = &st.vpn;
        let premium = st.license.tier != "free";
        let connected = v.state == "connected";
        let active = connected || v.state == "reconnecting";
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(self.tr("vpn.title")).size(18.0).strong());
                let (key, color) = match v.state.as_str() {
                    "connected" => ("vpn.connected", p.ok),
                    "reconnecting" => ("vpn.reconnecting", p.warn),
                    "error" => ("vpn.error", p.danger),
                    _ => ("vpn.disconnected", p.muted),
                };
                pill(ui, self.tr(key), color);
            });
            if let Some(name) = &v.gateway_name {
                ui.label(RichText::new(name).size(22.0).strong());
            }
            if let (Some(ip), Some(ep)) = (&v.tunnel_ip, &v.endpoint) {
                ui.label(
                    RichText::new(format!("{} {ip} · {ep}", self.tr("vpn.tunnel")))
                        .small()
                        .color(p.muted),
                );
            }
            if let Some(t) = v.since {
                ui.label(
                    RichText::new(format!(
                        "{} {} · {} {} · {} {}",
                        self.tr("vpn.since"),
                        fmt_time(t),
                        human_bytes(v.rx),
                        self.tr("vpn.rx"),
                        human_bytes(v.tx),
                        self.tr("vpn.tx")
                    ))
                    .small()
                    .color(p.muted),
                );
            }
            if v.kill_switch_active {
                ui.label(RichText::new(self.tr("vpn.blocking")).color(p.warn));
            }
            if let Some(e) = v.error.as_ref().filter(|_| !connected) {
                ui.label(RichText::new(e).small().color(p.danger));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let auto = self.tr("vpn.auto").to_owned();
                // While connected without an explicit choice, show where we are.
                let shown =
                    self.vpn_choice
                        .as_ref()
                        .or(if active { v.gateway.as_ref() } else { None });
                let label = shown
                    .and_then(|id| snap.gateways.iter().find(|g| &g.id == id))
                    .map_or(auto.clone(), |g| g.name.clone());
                egui::ComboBox::from_id_salt("vpn-location")
                    .selected_text(label)
                    .width(240.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.vpn_choice, None, auto);
                        for g in &snap.gateways {
                            let mut text = if g.available {
                                format!("{} ({})", g.name, g.country)
                            } else if v.china_mode && !g.stealth {
                                format!("{} — {}", g.name, self.tr("vpn.no_china"))
                            } else {
                                format!("{} — {}", g.name, self.tr("premium"))
                            };
                            if g.stealth {
                                text.push_str(" · 🛡");
                            }
                            ui.add_enabled_ui(g.available, |ui| {
                                ui.selectable_value(&mut self.vpn_choice, Some(g.id.clone()), text);
                            });
                        }
                    });
                let busy = snap.vpn_busy;
                if active {
                    if secondary(ui, p, self.tr("vpn.disconnect")).clicked() && !busy {
                        self.client.vpn_disconnect();
                    }
                    if self.vpn_choice.is_some()
                        && self.vpn_choice != v.gateway
                        && primary(ui, p, self.tr("vpn.switch")).clicked()
                        && !busy
                    {
                        self.client.vpn_connect(self.vpn_choice.clone());
                    }
                } else if primary(ui, p, self.tr("vpn.connect")).clicked() && !busy {
                    self.client.vpn_connect(self.vpn_choice.clone());
                }
                if busy {
                    ui.spinner();
                }
            });
            if snap.gateways.iter().any(|g| g.demo) {
                ui.label(
                    RichText::new(self.tr("vpn.demo_note"))
                        .small()
                        .color(p.muted),
                );
            }
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("vpn.data")).size(18.0).strong());
            match v.quota_left {
                Some(left) => {
                    let total = v.used_month + left;
                    #[allow(clippy::cast_precision_loss)]
                    let frac = if total == 0 {
                        1.0
                    } else {
                        v.used_month as f32 / total as f32
                    };
                    ui.add(
                        egui::ProgressBar::new(frac).desired_width(ui.available_width().min(420.0)),
                    );
                    ui.label(format!(
                        "{} {} · {} {}",
                        human_bytes(v.used_month),
                        self.tr("vpn.month"),
                        human_bytes(left),
                        self.tr("vpn.left")
                    ));
                }
                None => {
                    ui.label(format!(
                        "{} {} · {}",
                        human_bytes(v.used_month),
                        self.tr("vpn.month"),
                        self.tr("vpn.unlimited")
                    ));
                }
            }
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(self.tr("vpn.settings")).size(18.0).strong());
                if !premium {
                    pill(ui, self.tr("premium"), p.brand);
                }
            });
            let mut ks = v.kill_switch;
            if ui
                .add_enabled(
                    premium,
                    egui::Checkbox::new(&mut ks, self.tr("vpn.killswitch")),
                )
                .on_hover_text(self.tr("msg.uac"))
                .changed()
            {
                self.admin(&["vpn", "killswitch", if ks { "on" } else { "off" }]);
            }
            ui.label(
                RichText::new(self.tr("vpn.killswitch_help"))
                    .small()
                    .color(p.muted),
            );
            let mut china = v.china_mode;
            if ui
                .checkbox(&mut china, self.tr("vpn.china"))
                .on_hover_text(self.tr("msg.uac"))
                .changed()
            {
                self.admin(&["vpn", "china", if china { "on" } else { "off" }]);
            }
            ui.label(
                RichText::new(self.tr("vpn.china_help"))
                    .small()
                    .color(p.muted),
            );
            let mut lan = v.allow_lan;
            if ui
                .checkbox(&mut lan, self.tr("vpn.lan"))
                .on_hover_text(self.tr("msg.uac"))
                .changed()
            {
                self.admin(&["vpn", "lan", if lan { "on" } else { "off" }]);
            }
            ui.add_space(6.0);
            ui.label(RichText::new(self.tr("vpn.split")).strong());
            if !self.split.loaded {
                self.split.mode = match v.split_mode.as_str() {
                    "exclude" => 1,
                    "include" => 2,
                    _ => 0,
                };
                self.split.networks = v.split_networks.join(", ");
                self.split.loaded = true;
            }
            let lang = self.lang;
            ui.add_enabled_ui(premium, |ui| {
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.split.mode, 0, t(lang, "vpn.split.all"));
                    ui.radio_value(&mut self.split.mode, 1, t(lang, "vpn.split.exclude"));
                    ui.radio_value(&mut self.split.mode, 2, t(lang, "vpn.split.include"));
                });
                if self.split.mode != 0 {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.split.networks)
                            .hint_text("192.0.2.0/24, 1.1.1.1")
                            .desired_width(ui.available_width().min(420.0)),
                    );
                }
                let nets = parse_networks(&self.split.networks);
                let valid = self.split.mode == 0
                    || (!nets.is_empty() && nets.iter().all(|n| is_network(n)));
                if ui
                    .add_enabled(valid, egui::Button::new(self.tr("vpn.apply")))
                    .on_hover_text(self.tr("msg.uac"))
                    .clicked()
                {
                    let mode = ["all", "exclude", "include"][usize::from(self.split.mode.min(2))];
                    let mut args = vec!["vpn", "split", mode];
                    if self.split.mode != 0 {
                        args.extend(nets.iter().map(String::as_str));
                    }
                    self.admin(&args);
                    self.split.loaded = false;
                }
            });
            ui.label(
                RichText::new(self.tr("vpn.split_help"))
                    .small()
                    .color(p.muted),
            );
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("vpn.leaktest")).size(18.0).strong());
            ui.label(
                RichText::new(self.tr("vpn.leak_help"))
                    .small()
                    .color(p.muted),
            );
            if ui
                .add_enabled(
                    connected && !snap.vpn_busy,
                    egui::Button::new(self.tr("vpn.leak_run")),
                )
                .clicked()
            {
                self.client.vpn_leaktest();
            }
            if let Some(l) = &snap.leak {
                let (text, color) = if l.passed {
                    (self.tr("vpn.leak_ok"), p.ok)
                } else {
                    (self.tr("vpn.leak_found"), p.danger)
                };
                pill(ui, text, color);
                if !l.dns_checked {
                    ui.label(
                        RichText::new(self.tr("vpn.dns_skipped"))
                            .small()
                            .color(p.muted),
                    );
                }
                for prob in &l.problems {
                    ui.label(RichText::new(prob).small().color(p.danger));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{is_network, parse_networks};

    #[test]
    fn networks_are_split_on_separators() {
        assert_eq!(
            parse_networks(" 10.0.0.0/8, 1.1.1.1;192.0.2.0/24 \n"),
            ["10.0.0.0/8", "1.1.1.1", "192.0.2.0/24"]
        );
        assert_eq!(parse_networks(" , "), Vec::<String>::new());
        assert!(is_network("10.0.0.0/8") && is_network("1.1.1.1"));
        assert!(!is_network("10.0.0.0/33") && !is_network("example.com"));
    }
}
