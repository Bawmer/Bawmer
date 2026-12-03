//! The web & e-mail shield page.

use super::{card, fmt_time, pill, primary, secondary, App};
use crate::client::Snapshot;
use crate::theme::Palette;
use eframe::egui::{self, RichText};

/// Categories in display order with their string keys.
const CATEGORIES: [(&str, &str); 6] = [
    ("malware", "web.cat.malware"),
    ("phishing", "web.cat.phishing"),
    ("c2", "web.cat.c2"),
    ("suspicious", "web.cat.suspicious"),
    ("trackers", "web.cat.trackers"),
    ("ads", "web.cat.ads"),
];

/// Current action of a category from the status lists.
pub fn category_action<'a>(block: &[String], warn: &[String], cat: &str) -> &'a str {
    if block.iter().any(|c| c == cat) {
        "block"
    } else if warn.iter().any(|c| c == cat) {
        "warn"
    } else {
        "allow"
    }
}

impl App {
    #[allow(clippy::too_many_lines)] // one page, top to bottom
    pub(super) fn web(&mut self, ui: &mut egui::Ui, p: Palette, snap: &Snapshot) {
        let Some(st) = snap.status.as_ref() else {
            card(ui, p, |ui| {
                ui.label(RichText::new(self.tr("hero.sub.down")).color(p.muted));
            });
            return;
        };
        let w = &st.web;
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(self.tr("web.title")).size(18.0).strong());
                if !w.available {
                    pill(ui, self.tr("premium"), p.brand);
                } else if w.enabled {
                    pill(ui, self.tr("tile.on"), p.ok);
                } else {
                    pill(ui, self.tr("tile.off"), p.danger);
                }
            });
            if !w.available {
                ui.label(RichText::new(self.tr("web.premium_note")).color(p.muted));
            }
            ui.label(
                RichText::new(format!("{} {}", w.blocked_24h, self.tr("web.blocked_24h")))
                    .size(22.0)
                    .strong(),
            );
            ui.label(
                RichText::new(format!(
                    "{} {} · {} URLs · {} {}",
                    w.domains,
                    self.tr("web.domains"),
                    w.urls,
                    w.brands,
                    self.tr("web.brands")
                ))
                .small()
                .color(p.muted),
            );
            if let Some(e) = &w.error {
                ui.label(RichText::new(e).small().color(p.danger));
            }
            ui.add_space(6.0);
            ui.add_enabled_ui(w.available, |ui| {
                let mut on = w.enabled;
                if ui
                    .checkbox(&mut on, self.tr("web.shield"))
                    .on_hover_text(self.tr("msg.uac"))
                    .changed()
                {
                    self.admin(&["web", "shield", if on { "on" } else { "off" }]);
                }
                let mut dns = w.dns_filter;
                if ui
                    .checkbox(&mut dns, self.tr("web.dns"))
                    .on_hover_text(self.tr("msg.uac"))
                    .changed()
                {
                    self.admin(&["web", "dns", if dns { "on" } else { "off" }]);
                }
                ui.label(
                    RichText::new(if w.dns_active {
                        self.tr("web.dns_active")
                    } else {
                        self.tr("web.dns_help")
                    })
                    .small()
                    .color(p.muted),
                );
                let mut mail = w.email;
                if ui
                    .checkbox(&mut mail, self.tr("web.email"))
                    .on_hover_text(self.tr("msg.uac"))
                    .changed()
                {
                    self.admin(&["email", "shield", if mail { "on" } else { "off" }]);
                }
                ui.label(
                    RichText::new(self.tr("web.email_help"))
                        .small()
                        .color(p.muted),
                );
            });
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("web.check")).size(18.0).strong());
            ui.horizontal(|ui| {
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.web_url)
                        .hint_text("https://example.com/login")
                        .desired_width(ui.available_width().min(360.0)),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (primary(ui, p, self.tr("web.check_btn")).clicked() || enter)
                    && !self.web_url.trim().is_empty()
                {
                    self.client.web_check(self.web_url.trim().to_owned());
                }
            });
            if let Some(v) = &snap.web_check {
                let (key, color) = match v.action.as_str() {
                    "block" => ("web.verdict.block", p.danger),
                    "warn" => ("web.verdict.warn", p.warn),
                    _ => ("web.verdict.allow", p.ok),
                };
                ui.horizontal(|ui| {
                    pill(ui, self.tr(key), color);
                    ui.label(RichText::new(&v.host).strong());
                });
                ui.label(RichText::new(&v.reason).small().color(p.muted));
            }
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("web.categories")).size(18.0).strong());
            egui::Grid::new("web-cats")
                .num_columns(4)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    for (cat, key) in CATEGORIES {
                        ui.label(self.tr(key));
                        let cur = category_action(&w.block, &w.warn, cat);
                        for (action, label) in [
                            ("block", "web.act.block"),
                            ("warn", "web.act.warn"),
                            ("allow", "web.act.allow"),
                        ] {
                            if ui
                                .add_enabled(
                                    w.available,
                                    egui::Button::new(self.tr(label)).selected(cur == action),
                                )
                                .on_hover_text(self.tr("msg.uac"))
                                .clicked()
                                && cur != action
                            {
                                self.admin(&["web", "category", cat, action]);
                            }
                        }
                        ui.end_row();
                    }
                });
            ui.add_space(6.0);
            ui.label(RichText::new(self.tr("web.lists")).strong());
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.web_domain)
                        .hint_text("example.com")
                        .desired_width(ui.available_width().min(240.0)),
                );
                let d = self.web_domain.trim().to_owned();
                if secondary(ui, p, self.tr("web.allow")).clicked() && !d.is_empty() {
                    self.admin(&["web", "allow", &d]);
                    self.web_domain.clear();
                }
                if secondary(ui, p, self.tr("web.block")).clicked() && !d.is_empty() {
                    self.admin(&["web", "block", &d]);
                    self.web_domain.clear();
                }
            });
            for (list, key) in [
                (&w.allow_domains, "web.allowed"),
                (&w.block_domains, "web.blocked"),
            ] {
                for d in list {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{} {d}", self.tr(key))).small());
                        if ui
                            .small_button("✕")
                            .on_hover_text(self.tr("msg.uac"))
                            .clicked()
                        {
                            self.admin(&["web", "unlist", d]);
                        }
                    });
                }
            }
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("web.events")).size(18.0).strong());
            if snap.web_events.is_empty() {
                ui.label(RichText::new(self.tr("web.no_events")).color(p.muted));
            }
            for e in snap.web_events.iter().take(15) {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(fmt_time(e.ts)).small().color(p.muted));
                    let color = match e.action.as_str() {
                        "block" => p.danger,
                        "warn" => p.warn,
                        _ => p.muted,
                    };
                    pill(ui, &e.source, color);
                    ui.label(
                        RichText::new(e.url.as_deref().unwrap_or(&e.host))
                            .small()
                            .strong(),
                    );
                    ui.label(RichText::new(&e.reason).small().color(p.muted));
                });
            }
            ui.add_space(6.0);
            ui.label(
                RichText::new(self.tr("web.extension_help"))
                    .small()
                    .color(p.muted),
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::category_action;

    #[test]
    fn category_actions_from_status() {
        let block = vec!["malware".to_owned()];
        let warn = vec!["suspicious".to_owned()];
        assert_eq!(category_action(&block, &warn, "malware"), "block");
        assert_eq!(category_action(&block, &warn, "suspicious"), "warn");
        assert_eq!(category_action(&block, &warn, "ads"), "allow");
    }
}
