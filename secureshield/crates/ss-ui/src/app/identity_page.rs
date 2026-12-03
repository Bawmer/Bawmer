//! Passwords, Breach monitor and Privacy pages.

use super::{card, fmt_time, pill, primary, secondary, App};
use crate::client::lock;
use crate::identity::IdSnapshot;
use crate::theme::Palette;
use data_encoding::BASE64;
use eframe::egui::{self, RichText};
use ss_platform::privacy::Capability;
use ss_vault::agent::{Request, Response};
use ss_vault::monitor::guidance;
use std::time::Instant;
use zeroize::Zeroize;

/// Form and cache state of the Passwords page.
#[derive(Default)]
pub struct VaultForm {
    master: String,
    confirm: String,
    query: String,
    /// Entry summaries (no secrets), refreshed on actions only, so an open
    /// page does not keep the vault from auto-locking.
    items: Vec<serde_json::Value>,
    loaded: bool,
    audit: Option<serde_json::Value>,
    title: String,
    user: String,
    pass: String,
    url: String,
    import_path: String,
    totp: Option<(String, String)>,
    error: Option<String>,
    copied_at: Option<Instant>,
    /// Address typed on the breach page.
    pub email: String,
}

impl Drop for VaultForm {
    fn drop(&mut self) {
        self.master.zeroize();
        self.confirm.zeroize();
        self.pass.zeroize();
    }
}

fn s<'a>(v: &'a serde_json::Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

/// Text for a guidance step key.
pub fn step_key(step: &str) -> &'static str {
    match step {
        "change_password" => "br.step.change",
        "check_reuse" => "br.step.reuse",
        "enable_2fa" => "br.step.2fa",
        "phishing_watch" => "br.step.phishing",
        _ => "br.step.accounts",
    }
}

impl App {
    fn vault(&self, req: Request) -> Response {
        self.identity.agent.handle(req)
    }

    fn vault_error(&mut self, r: &Response) {
        self.vf.error = Some(match r.code.as_deref() {
            Some("wrong_password") => self.tr("pw.wrong").to_owned(),
            Some("premium") => self.tr("pw.premium").to_owned(),
            Some("throttled") => self.tr("pw.throttled").to_owned(),
            _ => r.error.clone().unwrap_or_default(),
        });
    }

    fn reload_items(&mut self) {
        let r = self.vault(Request::List {
            query: self.vf.query.clone(),
        });
        if r.ok {
            self.vf.items = r.data.as_array().cloned().unwrap_or_default();
            self.vf.loaded = true;
        } else {
            self.vf.items.clear();
            self.vf.loaded = false;
        }
    }

    fn copy_secret(&mut self, ui: &egui::Ui, text: &str) {
        ui.ctx().copy_text(text.to_owned());
        self.vf.copied_at = Some(Instant::now());
        lock(&self.client.notice).replace(crate::client::Notice {
            ok: true,
            text: self.tr("pw.copied").to_owned(),
        });
    }

    /// Clear the clipboard 30 s after a password was copied.
    pub(super) fn clipboard_tick(&mut self, ctx: &egui::Context) {
        if let Some(t) = self.vf.copied_at {
            if t.elapsed().as_secs() >= 30 {
                ctx.copy_text(String::new());
                self.vf.copied_at = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs(1));
            }
        }
    }

    #[allow(clippy::too_many_lines)] // one page, top to bottom
    pub(super) fn passwords(&mut self, ui: &mut egui::Ui, p: Palette) {
        let st = self.identity.agent.status();
        let agent_error = lock(&self.identity.snap).agent_error.clone();
        if !st.unlocked {
            self.vf.loaded = false;
            self.vf.items.clear();
            self.vf.audit = None;
            self.vf.totp = None;
        } else if !self.vf.loaded {
            self.reload_items();
        }
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(self.tr("pw.title")).size(18.0).strong());
                if !st.premium {
                    pill(ui, self.tr("premium"), p.brand);
                } else if st.unlocked {
                    pill(ui, self.tr("pw.unlocked"), p.ok);
                } else if st.exists {
                    pill(ui, self.tr("pw.locked"), p.warn);
                }
            });
            ui.label(RichText::new(self.tr("pw.explain")).small().color(p.muted));
            if let Some(e) = &agent_error {
                ui.label(
                    RichText::new(format!("{} ({e})", self.tr("pw.agent_other")))
                        .small()
                        .color(p.warn),
                );
            }
            ui.add_space(6.0);
            if !st.exists {
                ui.label(self.tr("pw.create_help"));
                ui.add(
                    egui::TextEdit::singleline(&mut self.vf.master)
                        .password(true)
                        .hint_text(crate::i18n::t(self.lang, "pw.master")),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.vf.confirm)
                        .password(true)
                        .hint_text(crate::i18n::t(self.lang, "pw.confirm")),
                );
                if !self.vf.master.is_empty() {
                    let r = self.vault(Request::Strength {
                        password: self.vf.master.clone(),
                    });
                    if r.ok {
                        ui.label(
                            RichText::new(format!(
                                "{}: {}/4",
                                self.tr("pw.strength"),
                                r.data["score"]
                            ))
                            .small()
                            .color(p.muted),
                        );
                    }
                }
                if primary(ui, p, self.tr("pw.create")).clicked() {
                    if self.vf.master == self.vf.confirm {
                        let r = self.vault(Request::Create {
                            master: self.vf.master.clone(),
                        });
                        if r.ok {
                            self.vf.error = None;
                        } else {
                            self.vault_error(&r);
                        }
                    } else {
                        self.vf.error = Some(self.tr("pw.mismatch").to_owned());
                    }
                    self.vf.master.zeroize();
                    self.vf.confirm.zeroize();
                }
            } else if !st.unlocked {
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.vf.master)
                        .password(true)
                        .hint_text(crate::i18n::t(self.lang, "pw.master")),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if primary(ui, p, self.tr("pw.unlock")).clicked() || enter {
                    let r = self.vault(Request::Unlock {
                        master: self.vf.master.clone(),
                    });
                    self.vf.master.zeroize();
                    if r.ok {
                        self.vf.error = None;
                        self.reload_items();
                    } else {
                        self.vault_error(&r);
                    }
                }
            } else {
                ui.horizontal(|ui| {
                    ui.label(format!(
                        "{} {} · {} {} {}",
                        st.entries,
                        self.tr("pw.entries"),
                        self.tr("pw.locks_in"),
                        st.locks_in_secs / 60 + 1,
                        self.tr("pw.minutes")
                    ));
                    if secondary(ui, p, self.tr("pw.lock")).clicked() {
                        self.identity.agent.lock();
                    }
                });
            }
            if let Some(e) = &self.vf.error {
                ui.label(RichText::new(e).small().color(p.danger));
            }
        });
        if !st.unlocked {
            return;
        }
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.vf.query)
                        .hint_text(crate::i18n::t(self.lang, "pw.search"))
                        .desired_width(260.0),
                );
                if r.changed() {
                    self.reload_items();
                }
            });
            ui.add_space(4.0);
            let mut action: Option<(&'static str, String)> = None;
            egui::Grid::new("vault-items")
                .striped(true)
                .num_columns(4)
                .show(ui, |ui| {
                    for i in &self.vf.items {
                        let id = s(i, "id").to_owned();
                        ui.label(RichText::new(s(i, "title")).strong());
                        ui.label(s(i, "username"));
                        ui.label(
                            RichText::new(i["urls"].get(0).and_then(|u| u.as_str()).unwrap_or(""))
                                .small()
                                .color(p.muted),
                        );
                        ui.horizontal(|ui| {
                            if s(i, "kind") == "login" {
                                if ui.small_button(self.tr("pw.copy_user")).clicked() {
                                    action = Some(("user", id.clone()));
                                }
                                if ui.small_button(self.tr("pw.copy_pass")).clicked() {
                                    action = Some(("pass", id.clone()));
                                }
                            }
                            if i["has_totp"].as_bool() == Some(true)
                                && ui.small_button("2FA").clicked()
                            {
                                action = Some(("totp", id.clone()));
                            }
                            if ui
                                .small_button("🗑")
                                .on_hover_text(self.tr("pw.delete"))
                                .clicked()
                            {
                                action = Some(("delete", id.clone()));
                            }
                        });
                        ui.end_row();
                    }
                });
            if self.vf.items.is_empty() {
                ui.label(RichText::new(self.tr("pw.empty")).color(p.muted));
            }
            if let Some((title, code)) = &self.vf.totp {
                ui.label(
                    RichText::new(format!("{title}: {code}"))
                        .monospace()
                        .size(18.0),
                );
            }
            match action {
                Some((which @ ("user" | "pass"), id)) => {
                    let r = self.vault(Request::Get { id });
                    if r.ok {
                        let key = if which == "pass" {
                            "password"
                        } else {
                            "username"
                        };
                        let mut v = s(&r.data, key).to_owned();
                        self.copy_secret(ui, &v);
                        v.zeroize();
                    }
                }
                Some(("totp", id)) => {
                    let r = self.vault(Request::Totp { id: id.clone() });
                    if r.ok {
                        let title = self
                            .vf
                            .items
                            .iter()
                            .find(|i| s(i, "id") == id)
                            .map_or_else(String::new, |i| s(i, "title").to_owned());
                        self.vf.totp = Some((title, s(&r.data, "code").to_owned()));
                    }
                }
                Some(("delete", id)) => {
                    let r = self.vault(Request::Delete { id });
                    if !r.ok {
                        self.vault_error(&r);
                    }
                    self.reload_items();
                }
                _ => {}
            }
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("pw.add")).size(16.0).strong());
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.vf.title)
                        .hint_text(crate::i18n::t(self.lang, "pw.f.title"))
                        .desired_width(160.0),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.vf.user)
                        .hint_text(crate::i18n::t(self.lang, "pw.f.user"))
                        .desired_width(160.0),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.vf.pass)
                        .password(true)
                        .hint_text(crate::i18n::t(self.lang, "pw.f.pass"))
                        .desired_width(160.0),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.vf.url)
                        .hint_text("https://…")
                        .desired_width(180.0),
                );
            });
            ui.horizontal(|ui| {
                if secondary(ui, p, self.tr("pw.generate")).clicked() {
                    let r = self.vault(Request::Generate {
                        length: 20,
                        no_symbols: false,
                        words: 0,
                    });
                    if r.ok {
                        self.vf.pass.zeroize();
                        s(&r.data, "password").clone_into(&mut self.vf.pass);
                    }
                }
                if primary(ui, p, self.tr("pw.save")).clicked() && !self.vf.title.is_empty() {
                    let e = ss_vault::Entry::login(
                        &self.vf.title,
                        &self.vf.user,
                        &self.vf.pass,
                        &self.vf.url,
                    );
                    let r = self.vault(Request::Add { entry: e });
                    if r.ok {
                        self.vf.title.clear();
                        self.vf.user.clear();
                        self.vf.pass.zeroize();
                        self.vf.url.clear();
                        self.vf.error = None;
                    } else {
                        self.vault_error(&r);
                    }
                    self.reload_items();
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.vf.import_path)
                        .hint_text(crate::i18n::t(self.lang, "pw.import_hint"))
                        .desired_width(320.0),
                );
                if secondary(ui, p, self.tr("pw.import")).clicked() {
                    match std::fs::read(self.vf.import_path.trim()) {
                        Ok(mut data) => {
                            let r = self.vault(Request::Import {
                                data_b64: BASE64.encode(&data),
                            });
                            data.zeroize();
                            if r.ok {
                                lock(&self.client.notice).replace(crate::client::Notice {
                                    ok: true,
                                    text: format!("{} {}", r.data["added"], self.tr("pw.imported")),
                                });
                            } else {
                                self.vault_error(&r);
                            }
                            self.reload_items();
                        }
                        Err(e) => self.vf.error = Some(e.to_string()),
                    }
                }
            });
            ui.label(
                RichText::new(self.tr("pw.import_formats"))
                    .small()
                    .color(p.muted),
            );
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(self.tr("pw.health")).size(16.0).strong());
                if secondary(ui, p, self.tr("pw.check")).clicked() {
                    let r = self.vault(Request::Audit { online: false });
                    if r.ok {
                        let d = &r.data;
                        let n = |k: &str| d[k].as_array().map_or(0, Vec::len);
                        lock(&self.identity.snap).vault_health = Some((
                            u8::try_from(d["score"].as_u64().unwrap_or(0)).unwrap_or(0),
                            n("weak"),
                            n("reused"),
                            n("exposed"),
                        ));
                        self.vf.audit = Some(r.data.clone());
                    }
                }
            });
            if let Some(d) = &self.vf.audit {
                ui.label(
                    RichText::new(format!("{}/100", d["score"]))
                        .size(22.0)
                        .strong(),
                );
                for (k, key) in [
                    ("weak", "pw.weak"),
                    ("exposed", "pw.exposed"),
                    ("old", "pw.old"),
                    ("insecure_url", "pw.insecure"),
                ] {
                    let v = d[k].as_array().cloned().unwrap_or_default();
                    ui.collapsing(format!("{} ({})", self.tr(key), v.len()), |ui| {
                        for i in v {
                            ui.label(format!("{} — {}", s(&i, "title"), s(&i, "detail")));
                        }
                    });
                }
                let groups = d["reused"].as_array().cloned().unwrap_or_default();
                ui.collapsing(
                    format!("{} ({})", self.tr("pw.reused"), groups.len()),
                    |ui| {
                        for g in groups {
                            let names: Vec<&str> = g
                                .as_array()
                                .into_iter()
                                .flatten()
                                .map(|i| s(i, "title"))
                                .collect();
                            ui.label(names.join(", "));
                        }
                    },
                );
            } else {
                ui.label(
                    RichText::new(self.tr("pw.health_help"))
                        .small()
                        .color(p.muted),
                );
            }
        });
    }

    pub(super) fn breach(
        &mut self,
        ui: &mut egui::Ui,
        p: Palette,
        id: &IdSnapshot,
        available: bool,
    ) {
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(self.tr("br.title")).size(18.0).strong());
                if !available {
                    pill(ui, self.tr("premium"), p.brand);
                } else if id.open_findings() > 0 {
                    pill(ui, self.tr("tile.alert"), p.warn);
                } else if !id.emails.is_empty() {
                    pill(ui, self.tr("tile.on"), p.ok);
                }
            });
            ui.label(RichText::new(self.tr("br.explain")).small().color(p.muted));
            ui.add_space(6.0);
            ui.add_enabled_ui(available, |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.vf.email)
                            .hint_text("name@example.com")
                            .desired_width(260.0),
                    );
                    if primary(ui, p, self.tr("br.add")).clicked() {
                        let e = self.vf.email.trim().to_owned();
                        match self.identity.with_monitor(|m| m.add(&e)) {
                            Ok(_) => {
                                self.vf.email.clear();
                                self.identity.refresh(true);
                            }
                            Err(e) => self.vf.error = Some(e.to_string()),
                        }
                    }
                    if secondary(ui, p, self.tr("br.check")).clicked() {
                        self.identity.refresh(true);
                    }
                });
            });
            let mut remove = None;
            for e in &id.emails {
                ui.horizontal(|ui| {
                    ui.label(e);
                    if ui
                        .small_button("×")
                        .on_hover_text(self.tr("br.remove"))
                        .clicked()
                    {
                        remove = Some(e.clone());
                    }
                });
            }
            if let Some(e) = remove {
                let _ = self.identity.with_monitor(|m| m.remove(&e));
            }
            ui.label(
                RichText::new(format!(
                    "{}: {}",
                    self.tr("br.last_check"),
                    if id.last_check > 0 {
                        fmt_time(id.last_check)
                    } else {
                        self.tr("never").to_owned()
                    }
                ))
                .small()
                .color(p.muted),
            );
            if let Some(e) = id.breach_error.as_ref().or(self.vf.error.as_ref()) {
                ui.label(RichText::new(e).small().color(p.danger));
            }
        });
        ui.add_space(8.0);
        let mut resolve = None;
        if id.findings.is_empty() && !id.emails.is_empty() {
            card(ui, p, |ui| {
                ui.label(RichText::new(self.tr("br.none")).color(p.ok));
            });
        }
        for f in &id.findings {
            let b = &f.breach;
            card(ui, p, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&b.name).size(16.0).strong());
                    if f.resolved {
                        pill(ui, self.tr("br.handled"), p.ok);
                    } else {
                        pill(ui, self.tr("tile.alert"), p.warn);
                    }
                });
                ui.label(
                    RichText::new(format!(
                        "{} · {} · {} {}",
                        f.email,
                        b.date,
                        b.accounts,
                        self.tr("br.accounts")
                    ))
                    .small()
                    .color(p.muted),
                );
                ui.label(format!(
                    "{}: {}",
                    self.tr("br.exposed"),
                    b.fields.join(", ")
                ));
                if !b.description.is_empty() {
                    ui.label(RichText::new(&b.description).small());
                }
                if !f.resolved {
                    let g = guidance(b);
                    for st in &g.steps {
                        ui.label(format!("•  {}", self.tr(step_key(st))));
                    }
                    ui.horizontal(|ui| {
                        if let Some(u) = &g.change_url {
                            ui.hyperlink_to(self.tr("br.change"), u);
                        }
                        if secondary(ui, p, self.tr("br.resolve")).clicked() {
                            resolve = Some((b.id.clone(), f.email.clone()));
                        }
                    });
                }
            });
            ui.add_space(6.0);
        }
        if let Some((bid, email)) = resolve {
            let _ = self
                .identity
                .with_monitor(|m| Ok(m.resolve(&bid, Some(&email))));
        }
    }

    pub(super) fn privacy(&mut self, ui: &mut egui::Ui, p: Palette, id: &IdSnapshot) {
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("pv.now")).size(18.0).strong());
            let active: Vec<_> = id.in_use().collect();
            if active.is_empty() {
                ui.label(RichText::new(self.tr("pv.none_active")).color(p.ok));
            }
            for a in active {
                ui.horizontal(|ui| {
                    pill(ui, self.tr(cap_key(a.capability)), p.warn);
                    ui.label(&a.app);
                });
            }
            ui.label(
                RichText::new(self.tr("pv.alert_note"))
                    .small()
                    .color(p.muted),
            );
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("pv.permissions")).size(18.0).strong());
            if !cfg!(windows) {
                ui.label(RichText::new(self.tr("pv.no_store")).small().color(p.muted));
            }
            for cap in Capability::ALL {
                let apps: Vec<_> = id.access.iter().filter(|a| a.capability == cap).collect();
                let allowed = apps.iter().filter(|a| a.allowed == Some(true)).count();
                ui.collapsing(
                    format!(
                        "{} — {allowed} {}",
                        self.tr(cap_key(cap)),
                        self.tr("pv.allowed")
                    ),
                    |ui| {
                        for a in apps {
                            ui.horizontal(|ui| {
                                ui.label(match a.allowed {
                                    Some(true) => "✔",
                                    Some(false) => "✖",
                                    None => "·",
                                });
                                ui.label(RichText::new(&a.app).small());
                                if let Some(t) = a.last_start.and_then(|t| i64::try_from(t).ok()) {
                                    ui.label(
                                        RichText::new(format!(
                                            "{} {}",
                                            self.tr("pv.last_used"),
                                            fmt_time(t)
                                        ))
                                        .small()
                                        .color(p.muted),
                                    );
                                }
                            });
                        }
                    },
                );
            }
            ui.label(
                RichText::new(self.tr("pv.change_hint"))
                    .small()
                    .color(p.muted),
            );
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(self.tr("pv.trackers")).size(18.0).strong());
            let total: u64 = id.trackers.iter().map(|t| t.count).sum();
            ui.label(
                RichText::new(format!("{total} {}", self.tr("pv.trackers_30d")))
                    .size(22.0)
                    .strong(),
            );
            let mut by: std::collections::BTreeMap<&str, u64> = std::collections::BTreeMap::new();
            for t in &id.trackers {
                *by.entry(&t.owner).or_default() += t.count;
            }
            let mut top: Vec<_> = by.into_iter().collect();
            top.sort_by_key(|a| std::cmp::Reverse(a.1));
            let max = top.first().map_or(1, |x| x.1.max(1));
            for (o, n) in top.into_iter().take(8) {
                ui.horizontal(|ui| {
                    ui.add_sized([140.0, 18.0], egui::Label::new(o));
                    #[allow(clippy::cast_precision_loss)]
                    let frac = n as f32 / max as f32;
                    ui.add(
                        egui::ProgressBar::new(frac)
                            .desired_width(240.0)
                            .text(n.to_string()),
                    );
                });
            }
            if total == 0 {
                ui.label(
                    RichText::new(self.tr("pv.trackers_help"))
                        .small()
                        .color(p.muted),
                );
            }
        });
        ui.add_space(8.0);
        if let Some(r) = &id.report {
            card(ui, p, |ui| {
                ui.label(
                    RichText::new(format!("{} {}", self.tr("pv.report"), r.month))
                        .size(18.0)
                        .strong(),
                );
                ui.label(format!("{}: {}", self.tr("pv.r.monitored"), r.monitored));
                ui.label(format!(
                    "{}: {} · {}: {}",
                    self.tr("br.new"),
                    r.new_breaches.len(),
                    self.tr("pv.r.open"),
                    r.open_breaches
                ));
                ui.label(match (r.vault_score, r.vault_issues) {
                    (Some(sc), Some((w, re, e))) => format!(
                        "{}: {sc}/100 ({w} {}, {re} {}, {e} {})",
                        self.tr("pw.health"),
                        self.tr("pw.weak"),
                        self.tr("pw.reused"),
                        self.tr("pw.exposed")
                    ),
                    _ => format!("{}: {}", self.tr("pw.health"), self.tr("pv.r.unknown")),
                });
                ui.label(format!(
                    "{}: {}",
                    self.tr("pv.trackers_blocked"),
                    r.trackers_blocked
                        .map_or_else(|| self.tr("pv.r.unknown").to_owned(), |n| n.to_string())
                ));
                if let (Some(c), Some(m)) = (r.camera_apps, r.mic_apps) {
                    ui.label(format!(
                        "{}: {c} · {}: {m}",
                        self.tr("pv.r.camera"),
                        self.tr("pv.r.mic")
                    ));
                }
            });
        }
    }
}

fn cap_key(c: Capability) -> &'static str {
    match c {
        Capability::Camera => "pv.camera",
        Capability::Microphone => "pv.mic",
        Capability::Location => "pv.location",
        Capability::Contacts => "pv.contacts",
        Capability::ScreenCapture => "pv.screen",
    }
}
