//! UI strings, English and German (spec §6: en + de first).

/// UI language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    /// English.
    En,
    /// German.
    De,
}

impl Lang {
    /// From the OS locale (`LANG`, `LC_ALL`, or Windows' user default via env fallback).
    pub fn detect() -> Self {
        let v = ["LC_ALL", "LANG", "LANGUAGE"]
            .iter()
            .find_map(|k| std::env::var(k).ok())
            .unwrap_or_default();
        if v.to_ascii_lowercase().starts_with("de") {
            Self::De
        } else {
            Self::En
        }
    }
}

/// Every key, for completeness tests.
#[cfg(test)]
pub const KEYS: &[&str] = &[
    "nav.dashboard",
    "nav.protection",
    "nav.quarantine",
    "nav.history",
    "nav.settings",
    "state.protected",
    "state.attention",
    "state.paused",
    "state.down",
    "state.nosig",
    "hero.sub.protected",
    "hero.sub.down",
    "btn.quick_scan",
    "btn.full_scan",
    "btn.pause",
    "btn.resume",
    "btn.restore",
    "btn.restore_exclude",
    "btn.delete",
    "btn.update",
    "btn.retry",
    "btn.review",
    "btn.quarantine",
    "tile.antivirus",
    "tile.realtime",
    "tile.signatures",
    "tile.ransomware",
    "tile.firewall",
    "tile.vpn",
    "tile.web",
    "tile.identity",
    "tile.coming",
    "tile.on",
    "tile.off",
    "tile.paused",
    "tile.stale",
    "premium",
    "prot.realtime",
    "prot.watching",
    "prot.events",
    "prot.scanned",
    "prot.threats",
    "prot.recent",
    "prot.none",
    "prot.post_write",
    "q.title",
    "q.empty",
    "q.detected",
    "q.original",
    "hist.title",
    "hist.empty",
    "hist.files",
    "hist.threats",
    "set.title",
    "set.theme",
    "set.theme.system",
    "set.theme.light",
    "set.theme.dark",
    "set.language",
    "set.schedules",
    "set.no_schedules",
    "set.updates",
    "set.source",
    "set.not_configured",
    "set.about",
    "set.signatures",
    "set.service",
    "msg.uac",
    "msg.queued",
    "msg.done",
    "msg.failed",
    "msg.declined",
    "notif.threat",
    "last_scan",
    "never",
    "next",
];

/// Translate `key`. Keys that share a text today stay separate so translators
/// can diverge per context later.
#[allow(clippy::too_many_lines, clippy::match_same_arms)]
pub fn t(lang: Lang, key: &str) -> &'static str {
    let (en, de) = match key {
        "nav.dashboard" => ("Dashboard", "Übersicht"),
        "nav.protection" => ("Protection", "Schutz"),
        "nav.quarantine" => ("Quarantine", "Quarantäne"),
        "nav.history" => ("Scan history", "Scan-Verlauf"),
        "nav.settings" => ("Settings", "Einstellungen"),
        "state.protected" => ("You're protected", "Sie sind geschützt"),
        "state.attention" => ("Attention needed", "Handlung erforderlich"),
        "state.paused" => ("Protection paused", "Schutz pausiert"),
        "state.down" => ("Protection service not running", "Schutzdienst läuft nicht"),
        "state.nosig" => ("No signatures installed", "Keine Signaturen installiert"),
        "hero.sub.protected" => ("Real-time protection is on and signatures are current.", "Echtzeitschutz ist aktiv und die Signaturen sind aktuell."),
        "hero.sub.down" => ("Start the \"SecureShield Protection\" service or reinstall.", "Starten Sie den Dienst „SecureShield Protection“ oder installieren Sie neu."),
        "btn.quick_scan" => ("Run quick scan", "Schnellscan starten"),
        "btn.full_scan" => ("Full scan…", "Vollständiger Scan…"),
        "btn.pause" => ("Pause 15 min…", "15 Min. pausieren…"),
        "btn.resume" => ("Resume now…", "Jetzt fortsetzen…"),
        "btn.restore" => ("Restore…", "Wiederherstellen…"),
        "btn.restore_exclude" => ("Restore & allow…", "Wiederherstellen & zulassen…"),
        "btn.delete" => ("Delete…", "Löschen…"),
        "btn.update" => ("Check for updates", "Nach Updates suchen"),
        "btn.retry" => ("Retry", "Erneut versuchen"),
        "btn.review" => ("Review detections", "Funde prüfen"),
        "btn.quarantine" => ("Quarantine…", "In Quarantäne…"),
        "tile.antivirus" => ("Antivirus", "Virenschutz"),
        "tile.realtime" => ("Real-time protection", "Echtzeitschutz"),
        "tile.signatures" => ("Signatures", "Signaturen"),
        "tile.ransomware" => ("Ransomware Shield", "Ransomware-Schutz"),
        "tile.firewall" => ("Firewall", "Firewall"),
        "tile.vpn" => ("VPN", "VPN"),
        "tile.web" => ("Web Shield", "Web-Schutz"),
        "tile.identity" => ("Identity Monitor", "Identitätsschutz"),
        "tile.coming" => ("Coming in a later version", "Folgt in einer späteren Version"),
        "tile.on" => ("On", "Ein"),
        "tile.off" => ("Off", "Aus"),
        "tile.paused" => ("Paused", "Pausiert"),
        "tile.stale" => ("Out of date", "Veraltet"),
        "premium" => ("Premium", "Premium"),
        "prot.realtime" => ("Real-time protection", "Echtzeitschutz"),
        "prot.watching" => ("Watched folders", "Überwachte Ordner"),
        "prot.events" => ("file events", "Dateiereignisse"),
        "prot.scanned" => ("scanned", "geprüft"),
        "prot.threats" => ("threats", "Bedrohungen"),
        "prot.recent" => ("Recent detections", "Letzte Funde"),
        "prot.none" => ("No detections yet.", "Noch keine Funde."),
        "prot.post_write" => ("Files are checked right after they are written. Blocking before a program starts arrives with the kernel driver.", "Dateien werden direkt nach dem Schreiben geprüft. Blockieren vor dem Programmstart folgt mit dem Kerneltreiber."),
        "q.title" => ("Quarantine", "Quarantäne"),
        "q.empty" => ("Quarantine is empty.", "Die Quarantäne ist leer."),
        "q.detected" => ("Detected as", "Erkannt als"),
        "q.original" => ("Original location", "Ursprünglicher Ort"),
        "hist.title" => ("Scan history", "Scan-Verlauf"),
        "hist.empty" => ("No scans yet.", "Noch keine Scans."),
        "hist.files" => ("files", "Dateien"),
        "hist.threats" => ("threats", "Bedrohungen"),
        "set.title" => ("Settings", "Einstellungen"),
        "set.theme" => ("Theme", "Design"),
        "set.theme.system" => ("System", "System"),
        "set.theme.light" => ("Light", "Hell"),
        "set.theme.dark" => ("Dark", "Dunkel"),
        "set.language" => ("Language", "Sprache"),
        "set.schedules" => ("Scheduled scans", "Geplante Scans"),
        "set.no_schedules" => ("No scheduled scans.", "Keine geplanten Scans."),
        "set.updates" => ("Signature updates", "Signatur-Updates"),
        "set.source" => ("Update source", "Update-Quelle"),
        "set.not_configured" => ("not configured", "nicht eingerichtet"),
        "set.about" => ("About", "Über"),
        "set.signatures" => ("Signatures", "Signaturen"),
        "set.service" => ("Service", "Dienst"),
        "msg.uac" => ("Windows will ask for administrator approval.", "Windows fragt nach Administratorfreigabe."),
        "msg.queued" => ("Started", "Gestartet"),
        "msg.done" => ("Done", "Erledigt"),
        "msg.failed" => ("Failed", "Fehlgeschlagen"),
        "msg.declined" => ("Administrator approval was declined.", "Die Administratorfreigabe wurde abgelehnt."),
        "notif.threat" => ("Threat detected", "Bedrohung erkannt"),
        "last_scan" => ("Last scan", "Letzter Scan"),
        "never" => ("never", "nie"),
        "next" => ("next", "nächster"),
        _ => ("?", "?"),
    };
    match lang {
        Lang::En => en,
        Lang::De => de,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_translated() {
        for k in KEYS {
            assert_ne!(t(Lang::En, k), "?", "missing en: {k}");
            assert_ne!(t(Lang::De, k), "?", "missing de: {k}");
        }
    }
}
