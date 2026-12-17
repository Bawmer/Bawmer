//! Performance page (junk cleaner, startup manager, resource monitor, Boost,
//! Do-Not-Disturb, large/duplicate files, shredder, browser data) and the
//! Secure Browser page (Secure Browser, Bank Mode, bank site list).
//!
//! Slow work runs on background threads; results land in [`Shared`] and the
//! page shows them on the next repaint.

use super::{card, human_bytes, pill, primary, secondary, App};
use crate::client::{lock, Snapshot};
use crate::theme::Palette;
use eframe::egui::{self, RichText};
use ss_clean::browser::{self, Item as BrowserItem, Profile};
use ss_clean::files::{DupGroup, Found};
use ss_clean::junk::{self, Category, CategoryScan, Roots};
use ss_clean::startup;
use ss_clean::system::{DndMode, ResourceMonitor, Sample, SortBy};
use ss_safebrowse::{BankList, LaunchOptions, Mode, Session};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Results of background work.
#[derive(Default)]
pub struct Shared {
    junk: Option<Vec<CategoryScan>>,
    startup: Option<Vec<startup::Item>>,
    sample: Option<Sample>,
    large: Option<Vec<Found>>,
    dupes: Option<Vec<DupGroup>>,
    profiles: Option<Vec<Profile>>,
    /// Key of the task running now.
    busy: Option<&'static str>,
    /// Outcome of the last action (ok, text).
    message: Option<(bool, String)>,
    /// System cleaning state from the service (`Err`: not reachable).
    system: Option<Result<ss_ipc::SystemCleanInfo, String>>,
}

/// Page state.
pub struct PerfForm {
    shared: Arc<Mutex<Shared>>,
    junk_sel: BTreeSet<String>,
    sys_sel: BTreeSet<String>,
    sys_polled: Option<std::time::Instant>,
    sys_polling: Arc<AtomicBool>,
    monitor_on: Arc<AtomicBool>,
    monitor_started: bool,
    visited: bool,
    shred_path: String,
    shred_confirm: bool,
    browser_items: [bool; 4],
    dnd: DndMode,
    /// Secure Browser address field.
    url: String,
    bank_site: String,
    banks: BankList,
    session: Arc<AtomicBool>,
    browser: Option<ss_safebrowse::BrowserBin>,
}

impl Default for PerfForm {
    fn default() -> Self {
        Self {
            shared: Arc::default(),
            junk_sel: Category::ALL
                .iter()
                .filter(|c| c.default_selected())
                .map(|c| c.key().to_owned())
                .collect(),
            sys_sel: ss_clean::sysclean::Category::ALL
                .iter()
                .map(|c| c.key().to_owned())
                .collect(),
            sys_polled: None,
            sys_polling: Arc::default(),
            monitor_on: Arc::default(),
            monitor_started: false,
            visited: false,
            shred_path: String::new(),
            shred_confirm: false,
            browser_items: [true; 4],
            dnd: DndMode::load(&DndMode::path()),
            url: String::new(),
            bank_site: String::new(),
            banks: BankList::load(&banks_path()).unwrap_or_default(),
            session: Arc::default(),
            browser: ss_safebrowse::find(),
        }
    }
}

fn banks_path() -> PathBuf {
    ss_clean::user_dir().join("banks.json")
}

impl PerfForm {
    /// Run `work` on a background thread unless something else runs.
    fn spawn(&self, key: &'static str, work: impl FnOnce(&Mutex<Shared>) + Send + 'static) {
        {
            let mut s = lock(&self.shared);
            if s.busy.is_some() {
                return;
            }
            s.busy = Some(key);
            s.message = None;
        }
        let shared = self.shared.clone();
        std::thread::spawn(move || {
            work(&shared);
            lock(&shared).busy = None;
        });
    }

    /// Start a junk scan (also used by the dashboard's "Run Cleanup").
    pub fn scan_junk(&self) {
        self.spawn("pf.scanning", |s| {
            let r = junk::scan(&Roots::detect());
            let first = lock(s).startup.is_none();
            let items = first.then(startup::list);
            let mut g = lock(s);
            g.junk = Some(r);
            if items.is_some() {
                g.startup = items;
            }
        });
    }

    fn load_startup(&self) {
        self.spawn("pf.loading", |s| {
            let v = startup::list();
            lock(s).startup = Some(v);
        });
    }

    fn ensure_monitor(&mut self) {
        if self.monitor_started {
            return;
        }
        self.monitor_started = true;
        let on = self.monitor_on.clone();
        let shared = self.shared.clone();
        std::thread::spawn(move || {
            let mut m: Option<ResourceMonitor> = None;
            loop {
                if on.load(Ordering::Relaxed) {
                    let mon = m.get_or_insert_with(ResourceMonitor::new);
                    let s = mon.sample(8, SortBy::Cpu);
                    lock(&shared).sample = Some(s);
                } else {
                    m = None;
                }
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
        });
    }
}

fn set_message(s: &Mutex<Shared>, ok: bool, text: String) {
    lock(s).message = Some((ok, text));
}

impl App {
    fn premium(snap: &Snapshot) -> bool {
        snap.status
            .as_ref()
            .is_some_and(|s| s.license.tier != "free")
    }

    fn perf_status(&self, ui: &mut egui::Ui, p: Palette) {
        let lang = self.lang;
        let tr = |k: &str| crate::i18n::t(lang, k);
        let s = lock(&self.pf.shared);
        if let Some(k) = s.busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(tr(k)).color(p.muted));
            });
        }
        if let Some((ok, t)) = &s.message {
            ui.label(RichText::new(t).color(if *ok { p.ok } else { p.danger }));
        }
    }

    /// Dashboard quick action: open Performance and scan for junk.
    pub(super) fn run_cleanup(&mut self) {
        self.page = super::Page::Performance;
        self.pf.scan_junk();
    }

    #[allow(clippy::too_many_lines)] // one page, top to bottom
    pub(super) fn performance(&mut self, ui: &mut egui::Ui, p: Palette, snap: &Snapshot) {
        let lang = self.lang;
        let tr = |k: &str| crate::i18n::t(lang, k);
        let premium = Self::premium(snap);
        self.pf.monitor_on.store(true, Ordering::Relaxed);
        self.pf.ensure_monitor();
        if !std::mem::replace(&mut self.pf.visited, true) {
            self.pf.scan_junk();
        }
        self.perf_status(ui, p);

        // ---- junk cleaner ------------------------------------------------
        card(ui, p, |ui| {
            ui.label(RichText::new(tr("pf.junk")).size(18.0).strong());
            ui.label(RichText::new(tr("pf.junk_help")).small().color(p.muted));
            ui.add_space(6.0);
            let junk = lock(&self.pf.shared).junk.clone();
            match junk {
                None => {
                    if primary(ui, p, tr("pf.scan")).clicked() {
                        self.pf.scan_junk();
                    }
                }
                Some(scan) => {
                    let mut total = 0;
                    for c in &scan {
                        let mut on = self.pf.junk_sel.contains(&c.category);
                        ui.horizontal(|ui| {
                            let label = tr(&format!("pf.cat.{}", c.category));
                            if ui.checkbox(&mut on, label).changed() {
                                if on {
                                    self.pf.junk_sel.insert(c.category.clone());
                                } else {
                                    self.pf.junk_sel.remove(&c.category);
                                }
                            }
                            ui.label(
                                RichText::new(format!(
                                    "{} · {} {}",
                                    human_bytes(c.bytes),
                                    c.files,
                                    tr("pf.files")
                                ))
                                .color(p.muted),
                            );
                        });
                        if on {
                            total += c.bytes;
                        }
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let label = format!("{} ({})", tr("pf.clean"), human_bytes(total));
                        if primary(ui, p, &label).clicked() {
                            let cats: Vec<Category> = self
                                .pf
                                .junk_sel
                                .iter()
                                .filter_map(|k| Category::from_key(k))
                                .collect();
                            let freed = tr("pf.freed");
                            self.pf.spawn("pf.cleaning", move |s| {
                                let roots = Roots::detect();
                                let r = junk::clean(&roots, &cats);
                                let scan = junk::scan(&roots);
                                let mut g = lock(s);
                                g.junk = Some(scan);
                                g.message = Some((
                                    true,
                                    format!(
                                        "{freed} {} ({} files)",
                                        human_bytes(r.freed),
                                        r.deleted
                                    ),
                                ));
                            });
                        }
                        if secondary(ui, p, tr("pf.rescan")).clicked() {
                            self.pf.scan_junk();
                        }
                    });
                }
            }
        });
        ui.add_space(8.0);

        self.system_card(ui, p);
        ui.add_space(8.0);

        // ---- Boost, DND, monitor ------------------------------------------
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("pf.boost")).size(18.0).strong());
                if !premium {
                    pill(ui, tr("premium"), p.brand);
                }
            });
            ui.label(RichText::new(tr("pf.boost_help")).small().color(p.muted));
            ui.add_enabled_ui(premium, |ui| {
                if primary(ui, p, tr("pf.boost_btn")).clicked() {
                    let (freed_t, na, sugg) =
                        (tr("pf.boost_freed"), tr("pf.boost_na"), tr("pf.boost_sugg"));
                    self.pf.spawn("pf.boosting", move |s| {
                        let r = ss_clean::system::boost();
                        let mut t = match r.trimmed {
                            Some(n) => format!("{freed_t} {} ({n})", human_bytes(r.freed_bytes)),
                            None => na.to_owned(),
                        };
                        if !r.suggestions.is_empty() {
                            let names: Vec<_> =
                                r.suggestions.iter().map(|i| i.name.as_str()).collect();
                            let _ = write!(t, " · {sugg}: {}", names.join(", "));
                        }
                        set_message(s, true, t);
                    });
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("pf.dnd")).strong());
                    let before = self.pf.dnd;
                    ui.radio_value(&mut self.pf.dnd, DndMode::Off, tr("pf.dnd.off"));
                    ui.radio_value(&mut self.pf.dnd, DndMode::Auto, tr("pf.dnd.auto"));
                    ui.radio_value(&mut self.pf.dnd, DndMode::On, tr("pf.dnd.on"));
                    if before != self.pf.dnd {
                        if let Err(e) = self.pf.dnd.save(&DndMode::path()) {
                            set_message(&self.pf.shared, false, e.to_string());
                        }
                    }
                });
                ui.label(RichText::new(tr("pf.dnd_help")).small().color(p.muted));
            });
            ui.add_space(8.0);
            ui.label(RichText::new(tr("pf.monitor")).strong());
            if let Some(s) = lock(&self.pf.shared).sample.clone() {
                ui.label(format!(
                    "CPU {:.0}% · {} {} / {} · {} {}/s {} · {}/s {}",
                    s.cpu,
                    tr("pf.memory"),
                    human_bytes(s.mem_used),
                    human_bytes(s.mem_total),
                    tr("pf.network"),
                    human_bytes(s.net_rx),
                    tr("pf.net_in"),
                    human_bytes(s.net_tx),
                    tr("pf.net_out")
                ));
                egui::Grid::new("top").striped(true).show(ui, |ui| {
                    for h in ["pf.app", "CPU", "pf.memory", "pf.disk"] {
                        ui.label(
                            RichText::new(if h == "CPU" { h } else { tr(h) })
                                .small()
                                .strong(),
                        );
                    }
                    ui.end_row();
                    for pr in &s.top {
                        ui.label(&pr.name);
                        ui.label(format!("{:.1}%", pr.cpu));
                        ui.label(human_bytes(pr.memory));
                        ui.label(format!("{}/s", human_bytes(pr.disk)));
                        ui.end_row();
                    }
                });
            } else {
                ui.spinner();
            }
        });
        ui.add_space(8.0);

        // ---- startup manager ----------------------------------------------
        card(ui, p, |ui| {
            ui.label(RichText::new(tr("pf.startup")).size(18.0).strong());
            ui.label(RichText::new(tr("pf.startup_help")).small().color(p.muted));
            let items = lock(&self.pf.shared).startup.clone();
            let Some(items) = items else {
                if secondary(ui, p, tr("pf.show")).clicked() {
                    self.pf.load_startup();
                }
                return;
            };
            if items.is_empty() {
                ui.label(RichText::new(tr("pf.none")).color(p.muted));
            }
            for it in &items {
                ui.horizontal(|ui| {
                    let mut on = it.enabled;
                    if ui.checkbox(&mut on, &it.name).changed() {
                        let id = it.id.clone();
                        let admin = tr("pf.needs_admin");
                        self.pf.spawn("pf.loading", move |s| {
                            if let Err(e) = startup::set_enabled(&id, on) {
                                let t = match e {
                                    ss_clean::Error::Io(ref io)
                                        if io.kind() == std::io::ErrorKind::PermissionDenied =>
                                    {
                                        admin.to_owned()
                                    }
                                    e => e.to_string(),
                                };
                                set_message(s, false, t);
                            }
                            let v = startup::list();
                            lock(s).startup = Some(v);
                        });
                    }
                    let color = match it.impact {
                        startup::Impact::High => p.danger,
                        startup::Impact::Medium => p.warn,
                        _ => p.muted,
                    };
                    pill(ui, tr(&format!("pf.impact.{}", it.impact.key())), color);
                    ui.label(RichText::new(&it.command).small().color(p.muted));
                });
            }
        });
        ui.add_space(8.0);

        // ---- files: large, duplicates, shredder ---------------------------
        card(ui, p, |ui| {
            ui.label(RichText::new(tr("pf.files_title")).size(18.0).strong());
            ui.horizontal(|ui| {
                if secondary(ui, p, tr("pf.large")).clicked() {
                    self.pf.spawn("pf.searching", |s| {
                        let v = ss_clean::files::large(
                            &ss_clean::home().into_iter().collect::<Vec<_>>(),
                            100 * 1_048_576,
                            15,
                        );
                        lock(s).large = Some(v);
                    });
                }
                ui.add_enabled_ui(premium, |ui| {
                    if secondary(ui, p, tr("pf.dupes")).clicked() {
                        self.pf.spawn("pf.searching", |s| {
                            let v = ss_clean::files::duplicates(
                                &ss_clean::home().into_iter().collect::<Vec<_>>(),
                                1_048_576,
                            );
                            lock(s).dupes = Some(v);
                        });
                    }
                });
                if !premium {
                    pill(ui, tr("premium"), p.brand);
                }
            });
            if let Some(v) = lock(&self.pf.shared).large.clone() {
                for f in &v {
                    ui.label(
                        RichText::new(format!(
                            "{:>10}  {}",
                            human_bytes(f.bytes),
                            f.path.display()
                        ))
                        .monospace()
                        .small(),
                    );
                }
            }
            let dupes = lock(&self.pf.shared).dupes.clone();
            if let Some(groups) = dupes {
                let wasted: u64 = groups.iter().map(DupGroup::wasted).sum();
                ui.label(format!(
                    "{} {} · {}",
                    groups.len(),
                    tr("pf.groups"),
                    human_bytes(wasted)
                ));
                for g in groups.iter().take(10) {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("{} × {}", g.files.len(), human_bytes(g.bytes)))
                                .strong(),
                        );
                        if ui.small_button(tr("pf.keep_oldest")).clicked() {
                            let g = g.clone();
                            let freed = tr("pf.freed");
                            self.pf.spawn("pf.cleaning", move |s| {
                                let keep = g.files[0].path.clone();
                                let r = ss_clean::files::remove_copies(&g, &keep);
                                let mut sh = lock(s);
                                if let Some(d) = sh.dupes.as_mut() {
                                    d.retain(|x| x.hash != g.hash);
                                }
                                sh.message = Some(match r {
                                    Ok(b) => (true, format!("{freed} {}", human_bytes(b))),
                                    Err(e) => (false, e.to_string()),
                                });
                            });
                        }
                    });
                    for f in &g.files {
                        ui.label(
                            RichText::new(format!("   {}", f.path.display()))
                                .small()
                                .color(p.muted),
                        );
                    }
                }
            }
            ui.add_space(8.0);
            ui.label(RichText::new(tr("pf.shred")).strong());
            ui.label(RichText::new(tr("pf.shred_help")).small().color(p.muted));
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.pf.shred_path)
                        .hint_text(tr("pf.shred_hint"))
                        .desired_width(ui.available_width().min(360.0)),
                );
                ui.checkbox(&mut self.pf.shred_confirm, tr("pf.shred_confirm"));
                let ready = self.pf.shred_confirm && !self.pf.shred_path.trim().is_empty();
                if ui
                    .add_enabled(ready, egui::Button::new(tr("pf.shred_btn")))
                    .clicked()
                {
                    let path = PathBuf::from(self.pf.shred_path.trim());
                    self.pf.shred_path.clear();
                    self.pf.shred_confirm = false;
                    let done = tr("pf.shredded");
                    self.pf.spawn("pf.shredding", move |s| {
                        let r = ss_clean::shred::shred(&[path], 1);
                        let ok = r.failed.is_empty();
                        let mut t = format!("{done} {} ({})", r.files, human_bytes(r.bytes));
                        for (p, e) in &r.failed {
                            let _ = write!(t, " · {}: {e}", p.display());
                        }
                        set_message(s, ok, t);
                    });
                }
            });
        });
        ui.add_space(8.0);

        // ---- browser data -------------------------------------------------
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("pf.browser")).size(18.0).strong());
                if !premium {
                    pill(ui, tr("premium"), p.brand);
                }
            });
            ui.label(RichText::new(tr("pf.browser_help")).small().color(p.muted));
            let profiles = lock(&self.pf.shared).profiles.clone();
            let Some(profiles) = profiles else {
                if secondary(ui, p, tr("pf.show")).clicked() {
                    self.pf.spawn("pf.loading", |s| {
                        let v = browser::profiles();
                        lock(s).profiles = Some(v);
                    });
                }
                return;
            };
            for pr in &profiles {
                ui.label(format!("{} · {}", pr.browser.name(), pr.name));
            }
            if profiles.is_empty() {
                ui.label(RichText::new(tr("pf.none")).color(p.muted));
                return;
            }
            ui.add_enabled_ui(premium, |ui| {
                ui.horizontal(|ui| {
                    for (i, item) in BrowserItem::ALL.iter().enumerate() {
                        ui.checkbox(
                            &mut self.pf.browser_items[i],
                            tr(&format!("pf.bi.{}", item.key())),
                        );
                    }
                });
                let items: Vec<BrowserItem> = BrowserItem::ALL
                    .iter()
                    .zip(self.pf.browser_items)
                    .filter_map(|(i, on)| on.then_some(*i))
                    .collect();
                if ui
                    .add_enabled(!items.is_empty(), egui::Button::new(tr("pf.browser_btn")))
                    .clicked()
                {
                    let (done, entries) = (tr("pf.removed"), tr("pf.history_rows"));
                    self.pf.spawn("pf.cleaning", move |s| {
                        match browser::clear(&profiles, &items) {
                            Ok(r) => set_message(
                                s,
                                true,
                                format!(
                                    "{done} {} · {} {entries}",
                                    human_bytes(r.bytes),
                                    r.history_rows
                                ),
                            ),
                            Err(e) => set_message(s, false, e.to_string()),
                        }
                    });
                }
            });
        });
    }

    #[allow(clippy::too_many_lines)] // one page, top to bottom
    pub(super) fn secure_browser(&mut self, ui: &mut egui::Ui, p: Palette, snap: &Snapshot) {
        let lang = self.lang;
        let tr = |k: &str| crate::i18n::t(lang, k);
        let premium = Self::premium(snap);
        self.perf_status(ui, p);
        let active = self.pf.session.load(Ordering::Relaxed);
        card(ui, p, |ui| {
            ui.label(RichText::new(tr("sb.title")).size(18.0).strong());
            ui.label(RichText::new(tr("sb.help")).small().color(p.muted));
            ui.add_space(6.0);
            match &self.pf.browser {
                Some(b) => ui.label(
                    RichText::new(format!("{}: {}", tr("sb.browser"), b.name)).color(p.muted),
                ),
                None => ui.label(RichText::new(tr("sb.no_browser")).color(p.danger)),
            };
            if ss_safebrowse::extension_dir().is_none() {
                ui.label(RichText::new(tr("sb.no_extension")).small().color(p.warn));
            }
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.pf.url)
                        .hint_text("https://example.com")
                        .desired_width(ui.available_width().min(360.0)),
                );
            });
            let can = self.pf.browser.is_some() && !active;
            let mut launch = None;
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(can, egui::Button::new(tr("sb.open")))
                    .clicked()
                {
                    launch = Some(Mode::Secure);
                }
                ui.add_enabled_ui(can && premium, |ui| {
                    if ui.button(tr("sb.bank_open")).clicked() {
                        launch = Some(Mode::Bank);
                    }
                });
                if !premium {
                    pill(ui, tr("premium"), p.brand);
                }
            });
            if active {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr("sb.active"));
                });
            }
            if let Some(mode) = launch {
                self.launch_session(mode, premium);
            }
        });
        ui.add_space(8.0);
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("sb.bank")).size(18.0).strong());
                if !premium {
                    pill(ui, tr("premium"), p.brand);
                }
            });
            ui.label(RichText::new(tr("sb.bank_help")).small().color(p.muted));
            let mut remove = None;
            for h in &self.pf.banks.hosts {
                ui.horizontal(|ui| {
                    ui.label(h);
                    if ui.small_button("×").clicked() {
                        remove = Some(h.clone());
                    }
                });
            }
            if let Some(h) = remove {
                self.pf.banks.remove(&h);
                let _ = self.pf.banks.save(&banks_path());
            }
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.pf.bank_site)
                        .hint_text("mybank.com")
                        .desired_width(240.0),
                );
                if secondary(ui, p, tr("sb.add")).clicked() {
                    match self.pf.banks.add(self.pf.bank_site.trim()) {
                        Ok(_) => {
                            self.pf.bank_site.clear();
                            if let Err(e) = self.pf.banks.save(&banks_path()) {
                                set_message(&self.pf.shared, false, e.to_string());
                            }
                        }
                        Err(e) => set_message(&self.pf.shared, false, e.to_string()),
                    }
                }
            });
            ui.label(RichText::new(tr("sb.limits")).small().color(p.muted));
        });
    }

    fn launch_session(&mut self, mut mode: Mode, premium: bool) {
        let lang = self.lang;
        let tr = |k: &str| crate::i18n::t(lang, k);
        let input = if self.pf.url.trim().is_empty() {
            "https://duckduckgo.com"
        } else {
            self.pf.url.trim()
        };
        let url = match ss_safebrowse::normalize_url(input) {
            Ok(u) => u,
            Err(e) => {
                set_message(&self.pf.shared, false, e.to_string());
                return;
            }
        };
        if mode == Mode::Secure && premium && self.pf.banks.matching(&url).is_some() {
            mode = Mode::Bank;
        }
        // The web shield gets a say first.
        if let Ok(r) = self
            .client
            .call(&ss_ipc::Request::WebCheck { url: url.clone() })
        {
            if let Some(v) = r.web.filter(|v| v.action == "block") {
                set_message(
                    &self.pf.shared,
                    false,
                    format!("{} — {}: {}", tr("web.verdict.block"), v.host, v.reason),
                );
                return;
            }
        }
        let mut o = LaunchOptions::new(mode, url);
        if mode == Mode::Secure {
            o.profile = Some(ss_clean::user_dir().join("SecureBrowser"));
        }
        o.extension = ss_safebrowse::extension_dir();
        let active = self.pf.session.clone();
        let shared = self.pf.shared.clone();
        let ended = tr("sb.ended");
        active.store(true, Ordering::Relaxed);
        std::thread::spawn(move || {
            let r = Session::launch(&o).and_then(Session::wait);
            active.store(false, Ordering::Relaxed);
            match r {
                Ok(rep) if mode == Mode::Bank => set_message(
                    &shared,
                    rep.profile_removed,
                    format!("{ended} ({}×)", rep.clipboard_clears),
                ),
                Ok(_) => {}
                Err(e) => set_message(&shared, false, e.to_string()),
            }
        });
    }

    /// Stop sampling when the page is hidden.
    pub(super) fn perf_leave(&self) {
        self.pf.monitor_on.store(false, Ordering::Relaxed);
    }
}

impl App {
    /// Ask the service for the system-cleaning state (every 2 s while it
    /// works, every 30 s otherwise), off the UI thread.
    fn poll_system(&mut self) {
        let busy = matches!(&lock(&self.pf.shared).system, Some(Ok(i)) if i.busy);
        let every = std::time::Duration::from_secs(if busy { 2 } else { 30 });
        if self.pf.sys_polled.is_some_and(|t| t.elapsed() < every)
            || self.pf.sys_polling.swap(true, Ordering::SeqCst)
        {
            return;
        }
        self.pf.sys_polled = Some(std::time::Instant::now());
        let (client, shared, flag) = (
            self.client.clone(),
            self.pf.shared.clone(),
            self.pf.sys_polling.clone(),
        );
        std::thread::spawn(move || {
            let r = client
                .call(&ss_ipc::Request::SystemCleanStatus)
                .map_err(|e| e.to_string())
                .and_then(|r| r.system_clean.ok_or_else(|| r.message.unwrap_or_default()));
            lock(&shared).system = Some(r);
            flag.store(false, Ordering::SeqCst);
        });
    }

    fn system_request(&mut self, req: ss_ipc::Request) {
        let (client, shared) = (self.client.clone(), self.pf.shared.clone());
        if let Some(Ok(i)) = &mut lock(&shared).system {
            i.busy = true;
        }
        self.pf.sys_polled = Some(std::time::Instant::now());
        std::thread::spawn(move || match client.call(&req) {
            Ok(r) if r.ok => {
                if let Some(i) = r.system_clean {
                    lock(&shared).system = Some(Ok(i));
                }
            }
            Ok(r) => set_message(&shared, false, r.message.unwrap_or_default()),
            Err(e) => set_message(&shared, false, e.to_string()),
        });
    }

    fn system_card(&mut self, ui: &mut egui::Ui, p: Palette) {
        let lang = self.lang;
        let tr = |k: &str| crate::i18n::t(lang, k);
        self.poll_system();
        let state = lock(&self.pf.shared).system.clone();
        card(ui, p, |ui| {
            ui.label(RichText::new(tr("sc.title")).size(18.0).strong());
            ui.label(RichText::new(tr("sc.help")).small().color(p.muted));
            ui.add_space(6.0);
            let info = match state {
                None => {
                    ui.spinner();
                    return;
                }
                Some(Err(_)) => {
                    ui.label(RichText::new(tr("sc.no_service")).color(p.muted));
                    return;
                }
                Some(Ok(i)) => i,
            };
            let mut total = 0;
            for c in &info.categories {
                let mut on = self.pf.sys_sel.contains(&c.category);
                ui.horizontal(|ui| {
                    let label = tr(&format!("sc.cat.{}", c.category));
                    if ui.checkbox(&mut on, label).changed() {
                        if on {
                            self.pf.sys_sel.insert(c.category.clone());
                        } else {
                            self.pf.sys_sel.remove(&c.category);
                        }
                    }
                    ui.label(
                        RichText::new(format!(
                            "{} · {} {}",
                            human_bytes(c.bytes),
                            c.files,
                            tr("pf.files")
                        ))
                        .color(p.muted),
                    );
                });
                if on {
                    total += c.bytes;
                }
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if info.busy {
                    ui.spinner();
                    ui.label(RichText::new(tr("sc.busy")).color(p.muted));
                } else {
                    let label = format!("{} ({})", tr("sc.clean"), human_bytes(total));
                    let any = !self.pf.sys_sel.is_empty();
                    if ui
                        .add_enabled_ui(any, |ui| primary(ui, p, &label))
                        .inner
                        .clicked()
                    {
                        let categories = self.pf.sys_sel.iter().cloned().collect();
                        self.system_request(ss_ipc::Request::SystemClean { categories });
                    }
                }
            });
            let last = match info.last_run {
                Some(t) => format!(
                    "{}: {} · {} {}",
                    tr("sc.last"),
                    super::fmt_time(t),
                    human_bytes(info.last_freed),
                    tr("sc.freed")
                ),
                None => tr("sc.never").to_owned(),
            };
            ui.label(RichText::new(last).small().color(p.muted));
            ui.horizontal(|ui| {
                ui.label(tr("sc.auto"));
                let mut days = info.auto_days;
                for d in [0u32, 1, 7, 30] {
                    ui.radio_value(&mut days, d, tr(&format!("sc.auto.{d}")));
                }
                if days != info.auto_days {
                    // Changing the schedule is an administrator setting (UAC).
                    self.admin(&["clean", "system", "--auto-days", &days.to_string()]);
                    if let Some(Ok(i)) = &mut lock(&self.pf.shared).system {
                        i.auto_days = days;
                    }
                }
            });
        });
    }
}
