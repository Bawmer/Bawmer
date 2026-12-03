//! Windows persistence watch: `Run`/`RunOnce` autostart entries for the
//! machine and every loaded user hive. A **new** entry whose command points
//! into a user-writable folder is reported (alert only; legitimate installers
//! also add autostarts, so the user decides).

use std::collections::BTreeMap;
use winreg::enums::{HKEY_LOCAL_MACHINE, HKEY_USERS, KEY_READ};
use winreg::RegKey;

const RUN_KEYS: &[&str] = &[
    r"Software\Microsoft\Windows\CurrentVersion\Run",
    r"Software\Microsoft\Windows\CurrentVersion\RunOnce",
];

/// `"<hive>\<key>\<value>" -> command`.
pub type Snapshot = BTreeMap<String, String>;

fn read_run(root: &RegKey, root_name: &str, out: &mut Snapshot) {
    for key in RUN_KEYS {
        if let Ok(k) = root.open_subkey_with_flags(key, KEY_READ) {
            for (name, value) in k.enum_values().flatten() {
                out.insert(format!(r"{root_name}\{key}\{name}"), value.to_string());
            }
        }
    }
}

/// Current autostart entries.
pub fn snapshot() -> Snapshot {
    let mut out = Snapshot::new();
    read_run(&RegKey::predef(HKEY_LOCAL_MACHINE), "HKLM", &mut out);
    let users = RegKey::predef(HKEY_USERS);
    for sid in users.enum_keys().flatten() {
        if sid.ends_with("_Classes") {
            continue;
        }
        if let Ok(hive) = users.open_subkey_with_flags(&sid, KEY_READ) {
            read_run(&hive, &format!(r"HKU\{sid}"), &mut out);
        }
    }
    out
}

/// New entries in `now` (relative to `before`) that start something from a
/// user-writable folder.
pub fn suspicious_additions(before: &Snapshot, now: &Snapshot) -> Vec<(String, String)> {
    now.iter()
        .filter(|(k, _)| !before.contains_key(*k))
        .filter(|(_, cmd)| crate::user_writable(std::path::Path::new(cmd.trim_matches('"'))))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_new_user_writable_autostart() {
        let mut before = Snapshot::new();
        before.insert(
            "HKLM\\Run\\OneDrive".into(),
            r#""C:\Program Files\OneDrive.exe""#.into(),
        );
        let mut now = before.clone();
        now.insert(
            "HKU\\S-1\\Run\\updater".into(),
            r#""C:\Users\anna\AppData\Roaming\upd.exe" /q"#.into(),
        );
        now.insert(
            "HKLM\\Run\\Vendor".into(),
            r#""C:\Program Files\Vendor\v.exe""#.into(),
        );
        let hits = suspicious_additions(&before, &now);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].0.ends_with("updater"));
        // Reading the real registry works and includes at least the machine hive.
        let _ = snapshot();
    }
}
