//! The dashboard window.

use crate::client::{lock, Client, Snapshot};
use crate::i18n::{t, Lang};
use crate::model::{self, Issue, State, TileState};
use crate::theme::{self, Palette};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};

mod account_page;
mod identity_page;
mod perf_page;
mod vpn_page;
mod web_page;

/// Pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// Overview.
    Dashboard,
    /// Real-time protection + detections.
    Protection,
    /// Ransomware shield.
    Shield,
    /// Firewall.
    Firewall,
    /// VPN.
    Vpn,
    /// Web & e-mail shield.
    Web,
    /// Password manager.
    Passwords,
    /// Breach monitor.
    Breach,
    /// Privacy dashboard.
    Privacy,
    /// Performance & maintenance.
    Performance,
    /// Secure Browser and Bank Mode.
    SecureBrowser,
    /// Quarantine.
    Quarantine,
    /// Account, plan and devices.
    Account,
    /// Scan history.
    History,
    /// Settings.
    Settings,
}

/// Start-up options.
#[derive(Debug, Clone, Copy)]
pub struct Start {
    /// First page.
    pub page: Page,
    /// Minimize on start (autostart).
    pub minimized: bool,
    /// Theme preference.
    pub theme: egui::ThemePreference,
    /// Language.
    pub lang: Lang,
}

/// App state.
pub struct App {
    client: Client,
    page: Page,
    lang: Lang,
    theme: egui::ThemePreference,
    /// Hide-to-tray on close (Windows with tray).
    minimize_on_close: bool,
    quitting: bool,
    /// Minimize on the first frame (autostart).
    start_minimized: bool,
    /// Path typed into the firewall "block an app" field.
    block_path: String,
    /// VPN location picked in the drop-down (`None`: automatic).
    vpn_choice: Option<String>,
    /// Split-tunnel form.
    split: vpn_page::SplitForm,
    /// "Check a website" field.
    web_url: String,
    /// Allow/block domain field.
    web_domain: String,
    /// Vault agent, breach monitor, camera/mic watcher.
    identity: crate::identity::Identity,
    /// Passwords / breach page forms.
    vf: identity_page::VaultForm,
    /// Performance and Secure Browser pages.
    pf: perf_page::PerfForm,
    af: account_page::AccountForm,
    #[cfg(windows)]
    tray: Option<crate::tray::Tray>,
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

fn fmt_time(ts: i64) -> String {
    jiff::Timestamp::from_second(ts)
        .map(|t| {
            t.to_zoned(jiff::tz::TimeZone::system())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

impl App {
    /// Build the app (called once by eframe).
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        client: Client,
        identity: crate::identity::Identity,
        start: Start,
    ) -> Self {
        theme::install(&cc.egui_ctx, start.theme);
        let ctx = cc.egui_ctx.clone();
        client.spawn_poller(move |_| ctx.request_repaint());
        #[cfg(windows)]
        let tray = crate::tray::Tray::new(&cc.egui_ctx).ok();
        Self {
            client,
            page: start.page,
            lang: start.lang,
            theme: start.theme,
            #[cfg(windows)]
            minimize_on_close: tray.is_some(),
            #[cfg(not(windows))]
            minimize_on_close: false,
            quitting: false,
            start_minimized: start.minimized,
            block_path: String::new(),
            vpn_choice: None,
            split: vpn_page::SplitForm::default(),
            web_url: String::new(),
            web_domain: String::new(),
            identity,
            vf: identity_page::VaultForm::default(),
            pf: perf_page::PerfForm::default(),
            af: account_page::AccountForm::default(),
            #[cfg(windows)]
            tray,
        }
    }

    fn tr(&self, key: &str) -> &'static str {
        t(self.lang, key)
    }

    fn admin(&self, args: &[&str]) {
        self.client.admin(
            args.iter().map(|s| (*s).to_owned()).collect(),
            self.tr("msg.done").to_owned(),
            self.tr("msg.declined").to_owned(),
        );
    }
}

/// A rounded card.
fn card(ui: &mut egui::Ui, p: Palette, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

fn primary(ui: &mut egui::Ui, p: Palette, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(p.on_brand).strong())
            .fill(p.brand)
            .corner_radius(CornerRadius::same(20))
            .min_size(egui::vec2(0.0, 36.0)),
    )
}

fn secondary(ui: &mut egui::Ui, p: Palette, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(p.text))
            .fill(p.surface2)
            .corner_radius(CornerRadius::same(20))
            .min_size(egui::vec2(0.0, 36.0)),
    )
}

fn pill(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::new()
        .stroke(Stroke::new(1.0_f32, color))
        .corner_radius(CornerRadius::same(255))
        .inner_margin(Margin::symmetric(8, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(12.0).color(color).strong());
        });
}

fn human_bytes(b: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let f = b as f64;
    match b {
        0..1_048_576 => format!("{:.1} KiB", f / 1024.0),
        1_048_576..1_073_741_824 => format!("{:.1} MiB", f / 1_048_576.0),
        _ => format!("{:.2} GiB", f / 1_073_741_824.0),
    }
}

/// Protection score ring.
fn ring(ui: &mut egui::Ui, p: Palette, score: u8, color: Color32) {
    let size = 120.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let c = rect.center();
    let r = size / 2.0 - 8.0;
    painter.circle_stroke(c, r, Stroke::new(10.0_f32, p.surface2));
    let n = 96;
    let frac = f32::from(score) / 100.0;
    #[allow(clippy::cast_precision_loss)]
    let pts: Vec<egui::Pos2> = (0..=n)
        .map(|i| {
            let a =
                -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * frac * (i as f32 / n as f32);
            egui::pos2(c.x + r * a.cos(), c.y + r * a.sin())
        })
        .collect();
    if score > 0 {
        painter.add(egui::Shape::line(pts, Stroke::new(10.0_f32, color)));
    }
    painter.text(
        c,
        egui::Align2::CENTER_CENTER,
        score.to_string(),
        egui::FontId::proportional(34.0),
        p.text,
    );
}

impl App {
    fn nav(&mut self, ui: &mut egui::Ui, p: Palette) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let tex = ui.ctx().load_texture(
                "logo",
                egui::ColorImage::from_rgba_unmultiplied(
                    [28, 28],
                    &crate::icon::shield_rgba(28, [p.brand.r(), p.brand.g(), p.brand.b()]),
                ),
                egui::TextureOptions::LINEAR,
            );
            ui.image((tex.id(), egui::vec2(28.0, 28.0)));
            ui.label(RichText::new("SecureShield").size(18.0).strong());
        });
        ui.add_space(18.0);
        egui::ScrollArea::vertical()
            .max_height(ui.available_height() - 24.0)
            .auto_shrink([false, true])
            .show(ui, |ui| self.nav_items(ui, p));
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                    .small()
                    .color(p.muted),
            );
        });
    }

    fn nav_items(&mut self, ui: &mut egui::Ui, p: Palette) {
        for (page, key) in [
            (Page::Dashboard, "nav.dashboard"),
            (Page::Protection, "nav.protection"),
            (Page::Shield, "nav.shield"),
            (Page::Firewall, "nav.firewall"),
            (Page::Vpn, "nav.vpn"),
            (Page::Web, "nav.web"),
            (Page::Passwords, "nav.passwords"),
            (Page::Breach, "nav.breach"),
            (Page::Privacy, "nav.privacy"),
            (Page::Performance, "nav.performance"),
            (Page::SecureBrowser, "nav.secure_browser"),
            (Page::Quarantine, "nav.quarantine"),
            (Page::History, "nav.history"),
            (Page::Account, "nav.account"),
            (Page::Settings, "nav.settings"),
        ] {
            let selected = self.page == page;
            let btn = egui::Button::new(
                RichText::new(self.tr(key))
                    .color(if selected { p.text } else { p.muted })
                    .strong(),
            )
            .fill(if selected {
                p.surface2
            } else {
                Color32::TRANSPARENT
            })
            .corner_radius(CornerRadius::same(8))
            .min_size(egui::vec2(ui.available_width(), 34.0));
            if ui.add(btn).clicked() {
                self.page = page;
            }
        }
    }

    fn notice_bar(&self, ui: &mut egui::Ui, p: Palette) {
        let notice = lock(&self.client.notice).clone();
        if let Some(n) = notice {
            let color = if n.ok { p.ok } else { p.danger };
            ui.horizontal(|ui| {
                ui.label(RichText::new(if n.ok { "✔" } else { "✖" }).color(color));
                ui.label(RichText::new(&n.text).color(color));
                if ui.small_button("×").clicked() {
                    *lock(&self.client.notice) = None;
                }
            });
        }
    }

    fn dashboard(&mut self, ui: &mut egui::Ui, p: Palette, snap: &Snapshot) {
        let ov = model::overview(
            snap.status.as_ref(),
            &snap.threats,
            &snap.quarantined_paths(),
            snap.last_scan_end(),
            now(),
        );
        let color = match ov.state {
            State::Protected => p.ok,
            State::Paused | State::Attention => p.warn,
            State::NoSignatures | State::ServiceDown => p.danger,
        };
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ring(ui, p, ov.score, color);
                ui.add_space(16.0);
                ui.vertical(|ui| {
                    ui.add_space(8.0);
                    ui.label(RichText::new(self.tr(ov.state.key())).size(24.0).strong());
                    let sub = match ov.state {
                        State::Protected => self.tr("hero.sub.protected").to_owned(),
                        State::ServiceDown => {
                            format!(
                                "{} ({})",
                                self.tr("hero.sub.down"),
                                snap.error.clone().unwrap_or_default()
                            )
                        }
                        _ => ov
                            .issues
                            .iter()
                            .map(|i| self.issue_text(i))
                            .collect::<Vec<_>>()
                            .join(" · "),
                    };
                    ui.label(RichText::new(sub).color(p.muted));
                    let last = snap
                        .last_scan_end()
                        .map_or_else(|| self.tr("never").to_owned(), fmt_time);
                    ui.label(
                        RichText::new(format!("{}: {last}", self.tr("last_scan")))
                            .small()
                            .color(p.muted),
                    );
                    ui.add_space(6.0);
                    let unresolved = ov.issues.iter().any(|i| matches!(i, Issue::Unresolved(_)));
                    let incident = ov.issues.iter().any(|i| matches!(i, Issue::Ransomware(_)));
                    let mut go_review = false;
                    let mut go_incident = false;
                    let mut go_vault = false;
                    let mut go_cleanup = false;
                    ui.horizontal_wrapped(|ui| {
                        if incident && primary(ui, p, self.tr("btn.incident")).clicked() {
                            go_incident = true;
                        }
                        if unresolved && primary(ui, p, self.tr("btn.review")).clicked() {
                            go_review = true;
                        }
                        let running = snap.status.as_ref().is_some_and(|s| s.scan_running);
                        if primary(ui, p, self.tr("btn.quick_scan")).clicked() && !running {
                            self.client.quick_scan();
                        }
                        if secondary(ui, p, self.tr("btn.open_vault")).clicked() {
                            go_vault = true;
                        }
                        if secondary(ui, p, self.tr("btn.cleanup")).clicked() {
                            go_cleanup = true;
                        }
                        if secondary(ui, p, self.tr("btn.full_scan"))
                            .on_hover_text(self.tr("msg.uac"))
                            .clicked()
                        {
                            self.admin(&["service", "scan", "--full"]);
                        }
                        let paused = snap
                            .status
                            .as_ref()
                            .is_some_and(|s| s.realtime.paused_until.is_some());
                        let (label, args): (&str, &[&str]) = if paused {
                            (self.tr("btn.resume"), &["service", "resume"])
                        } else {
                            (
                                self.tr("btn.pause"),
                                &["service", "pause", "--minutes", "15"],
                            )
                        };
                        if secondary(ui, p, label)
                            .on_hover_text(self.tr("msg.uac"))
                            .clicked()
                        {
                            self.admin(args);
                        }
                    });
                    if go_review {
                        self.page = Page::Protection;
                    }
                    if go_incident {
                        self.page = Page::Shield;
                    }
                    if go_vault {
                        self.page = Page::Passwords;
                    }
                    if go_cleanup {
                        self.run_cleanup();
                    }
                });
            });
        });
        ui.add_space(8.0);
        let mut tiles = model::tiles(snap.status.as_ref(), now());
        {
            let id = lock(&self.identity.snap);
            let available = snap.status.as_ref().is_some_and(|s| s.breach.available);
            if let Some(t) = tiles.iter_mut().find(|t| t.title == "tile.identity") {
                *t = model::identity_tile(available, id.emails.len(), id.open_findings());
            }
        }
        let mut go_identity = false;
        let cols = if ui.available_width() > 900.0 { 4 } else { 3 };
        let gap = 12.0;
        #[allow(clippy::cast_precision_loss)]
        let w = ((ui.available_width() - gap * (cols as f32 - 1.0)) / cols as f32).floor();
        for row in tiles.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for tile in row {
                    ui.allocate_ui_with_layout(
                        egui::vec2(w, 104.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(w);
                            card(ui, p, |ui| {
                                ui.set_min_height(66.0);
                                ui.label(RichText::new(self.tr(tile.title)).strong());
                                ui.horizontal(|ui| match tile.state {
                                    TileState::On => pill(ui, self.tr("tile.on"), p.ok),
                                    TileState::Paused => pill(ui, self.tr("tile.paused"), p.warn),
                                    TileState::Warn if tile.title == "tile.signatures" => {
                                        pill(ui, self.tr("tile.stale"), p.warn);
                                    }
                                    TileState::Warn => pill(ui, self.tr("tile.alert"), p.warn),
                                    TileState::Off => pill(ui, self.tr("tile.off"), p.danger),
                                    TileState::Coming => pill(ui, self.tr("premium"), p.brand),
                                });
                                let detail = match (tile.state, tile.title, snap.status.as_ref()) {
                                    (TileState::Coming, _, _) => self.tr("tile.coming").to_owned(),
                                    (_, "tile.realtime", Some(st)) => format!(
                                        "{} {} · {} {}",
                                        st.realtime.scanned,
                                        self.tr("prot.scanned"),
                                        st.realtime.threats,
                                        self.tr("prot.threats")
                                    ),
                                    (TileState::On, "tile.ransomware", _) => {
                                        format!("{} {}", tile.detail, self.tr("sh.files"))
                                    }
                                    (TileState::On, "tile.behavior", _) => {
                                        format!("{} {}", tile.detail, self.tr("beh.detections"))
                                    }
                                    (TileState::On, "tile.web", _) => {
                                        format!("{} {}", tile.detail, self.tr("web.blocked_24h"))
                                    }
                                    (TileState::On, "tile.identity", _) => {
                                        format!("{} {}", tile.detail, self.tr("br.watched"))
                                    }
                                    (TileState::Warn, "tile.identity", _) => {
                                        format!("{} {}", tile.detail, self.tr("br.open"))
                                    }
                                    (TileState::Off, "tile.identity", _) => {
                                        self.tr("br.add_first").to_owned()
                                    }
                                    (TileState::On, "tile.firewall", _)
                                        if !tile.detail.is_empty() =>
                                    {
                                        self.tr("fw.stealth").to_owned()
                                    }
                                    _ => tile.detail.clone(),
                                };
                                ui.label(RichText::new(detail).small().color(p.muted));
                            });
                            if tile.title == "tile.identity"
                                && ui
                                    .interact(
                                        ui.min_rect(),
                                        ui.id().with("identity-tile"),
                                        egui::Sense::click(),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                            {
                                go_identity = true;
                            }
                        },
                    );
                }
            });
            ui.add_space(gap - 10.0);
        }
        if go_identity {
            self.page = Page::Breach;
        }
    }

    fn issue_text(&self, i: &Issue) -> String {
        let de = self.lang == Lang::De;
        match i {
            Issue::Ransomware(_) => self.tr("issue.ransomware").into(),
            Issue::FirewallOff => self.tr("issue.firewall_off").into(),
            Issue::RealtimeOff => if de {
                "Echtzeitschutz aus"
            } else {
                "Real-time protection off"
            }
            .into(),
            Issue::Paused(u) => format!(
                "{} {}",
                if de { "Pausiert bis" } else { "Paused until" },
                fmt_time(*u)
            ),
            Issue::StaleSignatures => if de {
                "Signaturen älter als 7 Tage"
            } else {
                "Signatures older than 7 days"
            }
            .into(),
            Issue::Unresolved(n) => format!(
                "{n} {}",
                if de {
                    "gemeldete Funde prüfen"
                } else {
                    "reported detection(s) to review"
                }
            ),
            Issue::NoRecentScan => if de {
                "Kein Scan seit 14 Tagen"
            } else {
                "No scan in 14 days"
            }
            .into(),
            Issue::UpdateFailed(_) => if de {
                "Letztes Update fehlgeschlagen"
            } else {
                "Last update failed"
            }
            .into(),
            Issue::VpnBlocked => self.tr("issue.vpn_blocked").into(),
        }
    }

    fn protection(&self, ui: &mut egui::Ui, p: Palette, snap: &Snapshot) {
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("prot.realtime")).size(18.0).strong());
            if let Some(st) = &snap.status {
                let rt = &st.realtime;
                ui.label(format!(
                    "{} {} · {} {} · {} {}",
                    rt.events,
                    self.tr("prot.events"),
                    rt.scanned,
                    self.tr("prot.scanned"),
                    rt.threats,
                    self.tr("prot.threats")
                ));
                ui.label(
                    RichText::new(self.tr("prot.post_write"))
                        .small()
                        .color(p.muted),
                );
                ui.collapsing(
                    format!("{} ({})", self.tr("prot.watching"), rt.watched.len()),
                    |ui| {
                        for w in &rt.watched {
                            ui.label(RichText::new(w).monospace().small());
                        }
                    },
                );
            }
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("beh.title")).size(18.0).strong());
            ui.label(RichText::new(self.tr("beh.explain")).small().color(p.muted));
            match snap.status.as_ref().map(|s| &s.behavior) {
                Some(b) if b.enabled => {
                    ui.label(format!(
                        "{} {} · {} {}",
                        b.rules,
                        self.tr("beh.rules"),
                        b.detections,
                        self.tr("beh.detections")
                    ));
                    if let Some(last) = &b.last {
                        ui.label(RichText::new(last).small().color(p.warn));
                    }
                }
                _ => {
                    ui.label(RichText::new(self.tr("tile.off")).color(p.danger));
                }
            }
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("prot.recent")).size(18.0).strong());
            if snap.threats.is_empty() {
                ui.label(RichText::new(self.tr("prot.none")).color(p.muted));
            }
            egui::Grid::new("threats")
                .striped(true)
                .num_columns(4)
                .show(ui, |ui| {
                    for th in snap.threats.iter().take(50) {
                        let c = if th.level == "malicious" {
                            p.danger
                        } else {
                            p.warn
                        };
                        ui.label(RichText::new(&th.name).color(c).strong());
                        if th.action == "reported" {
                            if secondary(ui, p, self.tr("btn.quarantine"))
                                .on_hover_text(self.tr("msg.uac"))
                                .clicked()
                            {
                                self.admin(&["quarantine", "add", &th.path]);
                            }
                        } else {
                            ui.label(&th.action);
                        }
                        let path = th
                            .inner_path
                            .as_ref()
                            .map_or_else(|| th.path.clone(), |i| format!("{} > {i}", th.path));
                        ui.label(RichText::new(path).small());
                        ui.label(RichText::new(fmt_time(th.ts)).small().color(p.muted));
                        ui.end_row();
                    }
                });
        });
    }

    fn shield(&self, ui: &mut egui::Ui, p: Palette, snap: &Snapshot) {
        let sh = snap.status.as_ref().map(|s| &s.shield);
        if let Some(inc) = sh.and_then(|s| s.incident.as_ref()) {
            egui::Frame::new()
                .fill(p.surface)
                .stroke(Stroke::new(2.0_f32, p.danger))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::same(18))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new(format!("⚠ {}", self.tr("sh.incident")))
                            .size(20.0)
                            .strong()
                            .color(p.danger),
                    );
                    ui.label(&inc.reason);
                    ui.label(
                        RichText::new(format!(
                            "{} · {} {}",
                            fmt_time(inc.started_at),
                            inc.affected.len(),
                            self.tr("sh.affected")
                        ))
                        .small()
                        .color(p.muted),
                    );
                    if !inc.suspects.is_empty() {
                        ui.label(
                            RichText::new(format!(
                                "{}: {}",
                                self.tr("sh.suspects"),
                                inc.suspects.join(", ")
                            ))
                            .small(),
                        );
                    }
                    ui.collapsing(self.tr("sh.affected"), |ui| {
                        for f in inc.affected.iter().take(200) {
                            ui.label(RichText::new(f).monospace().small());
                        }
                    });
                    ui.add_space(6.0);
                    let id = inc.id.to_string();
                    ui.horizontal_wrapped(|ui| {
                        if primary(ui, p, self.tr("btn.rollback"))
                            .on_hover_text(self.tr("msg.uac"))
                            .clicked()
                        {
                            self.admin(&["shield", "rollback", &id]);
                        }
                        if secondary(ui, p, self.tr("btn.resolve"))
                            .on_hover_text(self.tr("msg.uac"))
                            .clicked()
                        {
                            self.admin(&["shield", "resolve", &id]);
                        }
                    });
                });
            ui.add_space(8.0);
        }
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("sh.title")).size(18.0).strong());
            ui.label(RichText::new(self.tr("sh.explain")).small().color(p.muted));
            match sh {
                Some(sh) if sh.enabled => {
                    ui.label(format!(
                        "{} {} · {} {} · {}",
                        sh.protected_files,
                        self.tr("sh.files"),
                        sh.versions,
                        self.tr("sh.versions"),
                        human_bytes(sh.stored_bytes)
                    ));
                    ui.collapsing(
                        format!("{} ({})", self.tr("sh.folders"), sh.roots.len()),
                        |ui| {
                            for r in &sh.roots {
                                ui.label(RichText::new(r).monospace().small());
                            }
                        },
                    );
                }
                _ => {
                    ui.label(RichText::new(self.tr("sh.off")).color(p.danger));
                }
            }
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("sh.history")).size(18.0).strong());
            if snap.incidents.is_empty() {
                ui.label(RichText::new(self.tr("sh.none")).color(p.muted));
            }
            egui::Grid::new("incidents")
                .striped(true)
                .num_columns(4)
                .show(ui, |ui| {
                    for i in &snap.incidents {
                        ui.label(format!("#{}", i.id));
                        let st = match i.status.as_str() {
                            "active" => self.tr("sh.st.active"),
                            "rolled_back" => self.tr("sh.st.rolled_back"),
                            "resolved" => self.tr("sh.st.resolved"),
                            _ => "?",
                        };
                        ui.label(RichText::new(st).color(if i.status == "active" {
                            p.danger
                        } else {
                            p.muted
                        }));
                        ui.label(RichText::new(fmt_time(i.started_at)).small());
                        ui.label(
                            RichText::new(format!("{} · {}", i.affected.len(), i.reason)).small(),
                        );
                        ui.end_row();
                    }
                });
        });
    }

    fn firewall(&mut self, ui: &mut egui::Ui, p: Palette, snap: &Snapshot) {
        let fw = snap.status.as_ref().map(|s| &s.firewall);
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("fw.title")).size(18.0).strong());
            let Some(fw) = fw.filter(|f| f.available) else {
                ui.label(RichText::new(self.tr("fw.unavailable")).color(p.muted));
                return;
            };
            egui::Grid::new("profiles").num_columns(2).show(ui, |ui| {
                for pr in &fw.profiles {
                    ui.label(RichText::new(&pr.name).strong());
                    if pr.enabled {
                        pill(ui, self.tr("tile.on"), p.ok);
                    } else {
                        ui.label(RichText::new(self.tr("fw.profile_off")).color(p.danger));
                    }
                    ui.end_row();
                }
            });
            ui.label(
                RichText::new(format!(
                    "{}: {}",
                    self.tr("fw.network"),
                    fw.active_categories.join(", ")
                ))
                .small()
                .color(p.muted),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let mut on = fw.stealth;
                if ui
                    .checkbox(&mut on, self.tr("fw.stealth"))
                    .on_hover_text(self.tr("msg.uac"))
                    .changed()
                {
                    self.admin(&["firewall", "stealth", if on { "on" } else { "off" }]);
                }
            });
            ui.label(
                RichText::new(self.tr("fw.stealth_help"))
                    .small()
                    .color(p.muted),
            );
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("fw.rules")).size(18.0).strong());
            let rules = fw.map(|f| f.rules.as_slice()).unwrap_or_default();
            if rules.is_empty() {
                ui.label(RichText::new(self.tr("fw.no_rules")).color(p.muted));
            }
            for r in rules {
                ui.horizontal(|ui| {
                    let c = if r.action == "block" { p.danger } else { p.ok };
                    pill(ui, &format!("{} {}", r.action, r.direction), c);
                    ui.label(RichText::new(&r.program).small());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if secondary(ui, p, self.tr("btn.remove"))
                            .on_hover_text(self.tr("msg.uac"))
                            .clicked()
                        {
                            self.admin(&["firewall", "remove", &r.name]);
                        }
                    });
                });
            }
            ui.add_space(6.0);
            ui.label(RichText::new(self.tr("fw.block_app")).small());
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.block_path)
                        .hint_text(r"C:\Program Files\App\app.exe")
                        .desired_width(ui.available_width() - 120.0),
                );
                let path = self.block_path.trim().trim_matches('"').to_owned();
                let valid = path.to_ascii_lowercase().ends_with(".exe")
                    && std::path::Path::new(&path).is_absolute();
                if ui
                    .add_enabled(valid, egui::Button::new(self.tr("btn.block")))
                    .on_hover_text(self.tr("msg.uac"))
                    .clicked()
                {
                    self.admin(&["firewall", "block", &path]);
                    self.block_path.clear();
                }
            });
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.label(
                RichText::new(format!(
                    "{} ({})",
                    self.tr("fw.connections"),
                    snap.connections.len()
                ))
                .size(18.0)
                .strong(),
            );
            egui::Grid::new("conns")
                .striped(true)
                .num_columns(4)
                .show(ui, |ui| {
                    for c in snap.connections.iter().take(300) {
                        ui.label(RichText::new(c.process.as_deref().unwrap_or("?")).strong());
                        ui.label(RichText::new(&c.state).small());
                        ui.label(RichText::new(&c.local).monospace().small());
                        ui.label(RichText::new(&c.remote).monospace().small());
                        ui.end_row();
                    }
                });
        });
    }

    fn quarantine(&self, ui: &mut egui::Ui, p: Palette, snap: &Snapshot) {
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("q.title")).size(18.0).strong());
            if snap.quarantine.is_empty() {
                ui.label(RichText::new(self.tr("q.empty")).color(p.muted));
            }
            for q in &snap.quarantine {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&q.name).strong().color(
                            if q.level == "malicious" {
                                p.danger
                            } else {
                                p.warn
                            },
                        ));
                        ui.label(
                            RichText::new(format!(
                                "{}: {}",
                                self.tr("q.original"),
                                q.original_path
                            ))
                            .small(),
                        );
                        ui.label(
                            RichText::new(format!("{} · {} B", fmt_time(q.quarantined_at), q.size))
                                .small()
                                .color(p.muted),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if secondary(ui, p, self.tr("btn.delete"))
                            .on_hover_text(self.tr("msg.uac"))
                            .clicked()
                        {
                            self.admin(&["quarantine", "delete", &q.id]);
                        }
                        if secondary(ui, p, self.tr("btn.restore_exclude"))
                            .on_hover_text(self.tr("msg.uac"))
                            .clicked()
                        {
                            self.admin(&["quarantine", "restore", &q.id, "--exclude"]);
                        }
                        if secondary(ui, p, self.tr("btn.restore"))
                            .on_hover_text(self.tr("msg.uac"))
                            .clicked()
                        {
                            self.admin(&["quarantine", "restore", &q.id]);
                        }
                    });
                });
            }
        });
    }

    fn history(&self, ui: &mut egui::Ui, p: Palette, snap: &Snapshot) {
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("hist.title")).size(18.0).strong());
            if snap.history.is_empty() {
                ui.label(RichText::new(self.tr("hist.empty")).color(p.muted));
            }
            egui::Grid::new("history")
                .striped(true)
                .num_columns(5)
                .show(ui, |ui| {
                    for s in &snap.history {
                        ui.label(fmt_time(s.started_at));
                        ui.label(&s.kind);
                        ui.label(format!("{} {}", s.files, self.tr("hist.files")));
                        ui.label(
                            RichText::new(format!("{} {}", s.threats, self.tr("hist.threats")))
                                .color(if s.threats > 0 { p.danger } else { p.muted }),
                        );
                        ui.label(RichText::new(&s.status).small().color(p.muted));
                        ui.end_row();
                    }
                });
        });
    }

    fn settings(&mut self, ui: &mut egui::Ui, p: Palette, snap: &Snapshot) {
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("set.title")).size(18.0).strong());
            ui.horizontal(|ui| {
                ui.label(self.tr("set.theme"));
                for (pref, key) in [
                    (egui::ThemePreference::System, "set.theme.system"),
                    (egui::ThemePreference::Light, "set.theme.light"),
                    (egui::ThemePreference::Dark, "set.theme.dark"),
                ] {
                    if ui
                        .selectable_label(self.theme == pref, self.tr(key))
                        .clicked()
                    {
                        self.theme = pref;
                        ui.ctx().options_mut(|o| o.theme_preference = pref);
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(self.tr("set.language"));
                if ui
                    .selectable_label(self.lang == Lang::En, "English")
                    .clicked()
                {
                    self.lang = Lang::En;
                }
                if ui
                    .selectable_label(self.lang == Lang::De, "Deutsch")
                    .clicked()
                {
                    self.lang = Lang::De;
                }
            });
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("set.schedules")).size(18.0).strong());
            if snap.schedules.is_empty() {
                ui.label(RichText::new(self.tr("set.no_schedules")).color(p.muted));
            }
            for s in &snap.schedules {
                let next = s.next_run.map(fmt_time).unwrap_or_default();
                ui.label(format!(
                    "{} · {} {} · {} {next}",
                    s.kind,
                    s.every,
                    s.at,
                    self.tr("next")
                ));
            }
            ui.label(
                RichText::new("ssctl schedule add --every mon --at 09:00")
                    .monospace()
                    .small()
                    .color(p.muted),
            );
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("set.updates")).size(18.0).strong());
            if let Some(st) = &snap.status {
                ui.label(format!(
                    "{}: {}",
                    self.tr("set.signatures"),
                    st.signature_version
                        .map_or_else(|| "-".into(), |v| format!("v{v}"))
                ));
                ui.label(format!(
                    "{}: {}",
                    self.tr("set.source"),
                    st.update_source
                        .clone()
                        .unwrap_or_else(|| self.tr("set.not_configured").into())
                ));
                if let Some(e) = &st.update_last_error {
                    ui.label(RichText::new(e).small().color(p.danger));
                }
            }
            if secondary(ui, p, self.tr("btn.update")).clicked() {
                self.client.update_now();
            }
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("set.about")).size(18.0).strong());
            ui.label(format!(
                "SecureShield Premium {} (Preview)",
                env!("CARGO_PKG_VERSION")
            ));
            if let Some(st) = &snap.status {
                ui.label(
                    RichText::new(format!(
                        "{}: v{} · pid {}",
                        self.tr("set.service"),
                        st.version,
                        st.pid
                    ))
                    .small()
                    .color(p.muted),
                );
            }
            ui.label(
                RichText::new("Third-party licences: THIRD-PARTY-NOTICES.txt")
                    .small()
                    .color(p.muted),
            );
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if std::mem::take(&mut self.start_minimized) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        #[cfg(windows)]
        if let Some(tray) = &mut self.tray {
            let snap = lock(&self.client.snapshot).clone();
            match tray.poll(ctx, &snap) {
                Some(crate::tray::Action::Open) => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                Some(crate::tray::Action::QuickScan) => self.client.quick_scan(),
                Some(crate::tray::Action::Pause) => {
                    self.admin(&["service", "pause", "--minutes", "15"]);
                }
                Some(crate::tray::Action::Resume) => self.admin(&["service", "resume"]),
                Some(crate::tray::Action::Quit) => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                None => {}
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) && self.minimize_on_close && !self.quitting
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }

        // The extension or `ssctl vault` asked to open the vault.
        if self.identity.agent.take_show_request() {
            self.page = Page::Passwords;
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        self.clipboard_tick(ctx);
        // Locks and auto-lock show without input.
        ctx.request_repaint_after(std::time::Duration::from_secs(2));
        let p = theme::palette(ctx);
        let snap = lock(&self.client.snapshot).clone();
        let id_snap = lock(&self.identity.snap).clone();
        egui::SidePanel::left("nav")
            .exact_width(210.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(p.surface)
                    .inner_margin(Margin::same(14)),
            )
            .show(ctx, |ui| self.nav(ui, p));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg).inner_margin(Margin::same(22)))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        self.notice_bar(ui, p);
                        self.client.want_connections.store(
                            self.page == Page::Firewall,
                            std::sync::atomic::Ordering::Relaxed,
                        );
                        if self.page != Page::Performance {
                            self.perf_leave();
                        }
                        match self.page {
                            Page::Dashboard => self.dashboard(ui, p, &snap),
                            Page::Protection => self.protection(ui, p, &snap),
                            Page::Shield => self.shield(ui, p, &snap),
                            Page::Firewall => self.firewall(ui, p, &snap),
                            Page::Vpn => self.vpn(ui, p, &snap),
                            Page::Web => self.web(ui, p, &snap),
                            Page::Passwords => self.passwords(ui, p),
                            Page::Breach => self.breach(
                                ui,
                                p,
                                &id_snap,
                                snap.status.as_ref().is_some_and(|s| s.breach.available),
                            ),
                            Page::Privacy => self.privacy(ui, p, &id_snap),
                            Page::Performance => self.performance(ui, p, &snap),
                            Page::SecureBrowser => self.secure_browser(ui, p, &snap),
                            Page::Quarantine => self.quarantine(ui, p, &snap),
                            Page::History => self.history(ui, p, &snap),
                            Page::Account => self.account(ui, p),
                            Page::Settings => self.settings(ui, p, &snap),
                        }
                    });
            });
    }
}
