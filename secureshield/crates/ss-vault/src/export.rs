//! Export (plaintext CSV / JSON). The encrypted `vault.ssv` itself is the
//! backup format; these exports exist so data is never locked in — they are
//! available on every tier, including Free after a trial ends.

use crate::model::{Entry, Kind};
use crate::Error;
use zeroize::Zeroizing;

/// CSV columns (re-importable by [`crate::import`], Bitwarden-like names).
pub const CSV_HEADER: [&str; 9] = [
    "type", "name", "url", "username", "password", "totp", "notes", "folder", "favorite",
];

/// Export as CSV. Values are written as stored (no spreadsheet-formula
/// escaping, which would alter passwords).
///
/// # Errors
/// Serialisation failure.
pub fn csv(entries: &[Entry]) -> Result<Zeroizing<Vec<u8>>, Error> {
    let mut w = csv::Writer::from_writer(Vec::new());
    w.write_record(CSV_HEADER)
        .map_err(|e| Error::Format(e.to_string()))?;
    for e in entries {
        let kind = if e.kind == Kind::Note {
            "note"
        } else {
            "login"
        };
        w.write_record([
            kind,
            &e.title,
            &e.urls.join(" "),
            &e.username,
            &e.password,
            &e.totp,
            &e.notes,
            &e.folder,
            if e.favorite { "1" } else { "" },
        ])
        .map_err(|e| Error::Format(e.to_string()))?;
    }
    w.into_inner()
        .map(Zeroizing::new)
        .map_err(|e| Error::Format(e.to_string()))
}

/// Export as JSON (array of entries, all fields).
///
/// # Errors
/// Serialisation failure.
pub fn json(entries: &[Entry]) -> Result<Zeroizing<Vec<u8>>, Error> {
    serde_json::to_vec_pretty(entries)
        .map(Zeroizing::new)
        .map_err(|e| Error::Format(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_roundtrips_through_import() {
        let mut a = Entry::login("A, \"quoted\"", "u", "=p,w", "https://a.test");
        a.totp = "JBSWY3DPEHPK3PXP".into();
        a.favorite = true;
        a.folder = "F".into();
        let n = Entry::note("N", "line1\nline2");
        let out = csv(&[a.clone(), n]).unwrap();
        let back = crate::import::parse(&out).unwrap();
        assert_eq!(back.entries.len(), 2);
        let b = &back.entries[0];
        assert_eq!(
            (b.title.as_str(), b.password.as_str(), b.totp.as_str()),
            (a.title.as_str(), "=p,w", a.totp.as_str())
        );
        assert!(b.favorite);
        assert_eq!(b.folder, "F");
        assert_eq!(back.entries[1].kind, Kind::Note);
        assert_eq!(back.entries[1].notes, "line1\nline2");
        let j: Vec<Entry> = serde_json::from_slice(&json(&[a]).unwrap()).unwrap();
        assert_eq!(j[0].password, "=p,w");
    }
}
