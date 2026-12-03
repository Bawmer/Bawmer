//! Import from browsers and other password managers.
//!
//! Recognised by their headers:
//! - Chrome / Edge / Brave / Opera CSV (`name,url,username,password[,note]`);
//! - Firefox CSV (`url,username,password,httpRealm,…,timePasswordChanged`);
//! - Bitwarden CSV (`folder,favorite,type,name,notes,…,login_uri,…`) and
//!   unencrypted Bitwarden JSON;
//! - 1Password CSV (`Title,Url,Username,Password,OTPAuth,…`);
//! - any other CSV with recognisable column names (title/name, url/website,
//!   username/login/email, password, notes, totp/otp).
//!
//! Exports of other managers are plaintext: the caller should tell the user
//! to delete the file afterwards.

use crate::model::{host_of, Entry, Kind};
use crate::vault::Unlocked;
use crate::Error;
use serde::Deserialize;
use zeroize::Zeroizing;

/// Largest import file.
pub const MAX_IMPORT: usize = 32 * 1024 * 1024;

/// Result of parsing an export.
#[derive(Debug, Default)]
pub struct Imported {
    /// Detected format.
    pub format: &'static str,
    /// Entries (ids are assigned when added to the vault).
    pub entries: Vec<Entry>,
    /// Rows without anything to keep.
    pub skipped: usize,
}

/// Parse an export file (format detected from its content).
///
/// # Errors
/// Too large, not UTF-8, no recognisable columns, encrypted Bitwarden export.
pub fn parse(data: &[u8]) -> Result<Imported, Error> {
    if data.len() > MAX_IMPORT {
        return Err(Error::Invalid("the import file is too large".into()));
    }
    let text = std::str::from_utf8(data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data))
        .map_err(|_| Error::Invalid("the import file is not UTF-8 text".into()))?;
    if text.trim_start().starts_with('{') {
        return bitwarden_json(text);
    }
    csv_any(text)
}

#[derive(Default, Clone, Copy)]
struct Cols {
    title: Option<usize>,
    url: Option<usize>,
    user: Option<usize>,
    pass: Option<usize>,
    notes: Option<usize>,
    totp: Option<usize>,
    folder: Option<usize>,
    favorite: Option<usize>,
    kind: Option<usize>,
    changed: Option<usize>,
}

fn find(h: &[String], names: &[&str]) -> Option<usize> {
    names.iter().find_map(|n| h.iter().position(|c| c == n))
}

#[allow(clippy::too_many_lines)]
fn csv_any(text: &str) -> Result<Imported, Error> {
    let mut rd = csv::ReaderBuilder::new()
        .flexible(true)
        .trim(csv::Trim::Headers)
        .from_reader(text.as_bytes());
    let h: Vec<String> = rd
        .headers()
        .map_err(|e| Error::Invalid(format!("CSV: {e}")))?
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();
    let has = |n: &str| h.iter().any(|c| c == n);
    let format = if has("login_uri") || has("login_password") {
        "Bitwarden CSV"
    } else if has("httprealm") || has("formactionorigin") {
        "Firefox CSV"
    } else if has("otpauth") || (has("title") && has("url") && has("archived")) {
        "1Password CSV"
    } else if h.len() >= 4 && h[..4] == ["name", "url", "username", "password"] {
        "Chrome/Edge CSV"
    } else {
        "CSV"
    };
    let c = Cols {
        title: find(&h, &["name", "title", "account", "item", "entry"]),
        url: find(
            &h,
            &[
                "login_uri",
                "url",
                "website",
                "web site",
                "uri",
                "login url",
                "address",
            ],
        ),
        user: find(
            &h,
            &[
                "login_username",
                "username",
                "user name",
                "user",
                "login",
                "email",
                "e-mail",
            ],
        ),
        pass: find(&h, &["login_password", "password", "pass", "passwort"]),
        notes: find(&h, &["notes", "note", "comment", "comments", "extra"]),
        totp: find(
            &h,
            &[
                "login_totp",
                "otpauth",
                "totp",
                "otp",
                "one-time password",
                "2fa",
            ],
        ),
        folder: find(&h, &["folder", "group", "grouping", "category", "vault"]),
        favorite: find(&h, &["favorite", "favourite", "fav"]),
        kind: find(&h, &["type"]),
        changed: find(&h, &["timepasswordchanged"]),
    };
    if c.pass.is_none() && c.notes.is_none() {
        return Err(Error::Invalid(
            "no password column found; export as CSV with a header row".into(),
        ));
    }
    let mut out = Imported {
        format,
        ..Imported::default()
    };
    for rec in rd.records() {
        let rec = rec.map_err(|e| Error::Invalid(format!("CSV: {e}")))?;
        let get = |i: Option<usize>| {
            Zeroizing::new(i.and_then(|i| rec.get(i)).unwrap_or("").trim().to_owned())
        };
        let (title, url, user, pass, notes, totp) = (
            get(c.title),
            get(c.url),
            get(c.user),
            get(c.pass),
            get(c.notes),
            get(c.totp),
        );
        let is_note = get(c.kind).eq_ignore_ascii_case("note")
            || get(c.kind).eq_ignore_ascii_case("securenote");
        if pass.is_empty() && notes.is_empty() && !is_note {
            out.skipped += 1;
            continue;
        }
        let title = if title.is_empty() {
            host_of(&url).unwrap_or_else(|| "Imported".into())
        } else {
            (*title).clone()
        };
        let mut e = if is_note {
            Entry::note(&title, &notes)
        } else {
            let mut e = Entry::login(&title, &user, &pass, &url);
            e.notes.clone_from(&notes);
            e
        };
        e.totp.clone_from(&totp);
        e.folder.clone_from(&get(c.folder));
        e.favorite = matches!(
            get(c.favorite).to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        );
        // Firefox: milliseconds since the epoch.
        if let Ok(ms) = get(c.changed).parse::<i64>() {
            e.password_changed = ms / 1000;
        }
        out.entries.push(e);
    }
    Ok(out)
}

#[derive(Deserialize)]
struct BwFile {
    #[serde(default)]
    encrypted: bool,
    #[serde(default)]
    folders: Vec<BwFolder>,
    #[serde(default)]
    items: Vec<BwItem>,
}
#[derive(Deserialize)]
struct BwFolder {
    id: String,
    name: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BwItem {
    #[serde(rename = "type")]
    kind: u8,
    #[serde(default)]
    name: String,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    favorite: bool,
    #[serde(default)]
    folder_id: Option<String>,
    #[serde(default)]
    login: Option<BwLogin>,
}
#[derive(Deserialize)]
struct BwLogin {
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    totp: Option<String>,
    #[serde(default)]
    uris: Option<Vec<BwUri>>,
}
#[derive(Deserialize)]
struct BwUri {
    #[serde(default)]
    uri: Option<String>,
}

fn bitwarden_json(text: &str) -> Result<Imported, Error> {
    let f: BwFile = serde_json::from_str(text)
        .map_err(|e| Error::Invalid(format!("not a Bitwarden JSON export: {e}")))?;
    if f.encrypted {
        return Err(Error::Invalid(
            "this Bitwarden export is encrypted; export as unencrypted JSON or CSV".into(),
        ));
    }
    let mut out = Imported {
        format: "Bitwarden JSON",
        ..Imported::default()
    };
    for it in f.items {
        let mut e = match (it.kind, it.login) {
            (1, Some(l)) => {
                let mut e = Entry::login(
                    &it.name,
                    &l.username.unwrap_or_default(),
                    &Zeroizing::new(l.password.unwrap_or_default()),
                    "",
                );
                e.totp = l.totp.unwrap_or_default();
                e.urls = l
                    .uris
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|u| u.uri)
                    .filter(|u| !u.is_empty())
                    .collect();
                e
            }
            (2, _) => Entry::note(&it.name, ""),
            _ => {
                out.skipped += 1;
                continue;
            }
        };
        e.notes = it.notes.unwrap_or_default();
        e.favorite = it.favorite;
        if let Some(fid) = it.folder_id {
            e.folder = f
                .folders
                .iter()
                .find(|x| x.id == fid)
                .map(|x| x.name.clone())
                .unwrap_or_default();
        }
        if e.title.is_empty() {
            e.title = e
                .hosts()
                .first()
                .cloned()
                .unwrap_or_else(|| "Imported".into());
        }
        out.entries.push(e);
    }
    Ok(out)
}

/// Add imported entries, skipping exact duplicates (same title, user name,
/// password and URLs, or same note). Returns (added, duplicates).
///
/// # Errors
/// Vault full.
pub fn merge(v: &mut Unlocked, entries: Vec<Entry>) -> Result<(usize, usize), Error> {
    let key = |e: &Entry| {
        use sha2::Digest;
        let s = Zeroizing::new(format!(
            "{:?}\u{0}{}\u{0}{}\u{0}{}\u{0}{}\u{0}{}",
            e.kind,
            e.title,
            e.username,
            e.password,
            e.urls.join("\u{1}"),
            if e.kind == Kind::Note {
                e.notes.as_str()
            } else {
                ""
            }
        ));
        <[u8; 32]>::from(sha2::Sha256::digest(s.as_bytes()))
    };
    let mut seen: std::collections::HashSet<[u8; 32]> = v.entries().iter().map(key).collect();
    let (mut added, mut dup) = (0, 0);
    for e in entries {
        if seen.insert(key(&e)) {
            v.add(e)?;
            added += 1;
        } else {
            dup += 1;
        }
    }
    Ok((added, dup))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chrome_firefox_onepassword_generic() {
        let chrome = "name,url,username,password,note\nexample.com,https://example.com/login,me,pw1,\n,https://nameless.test/,u,pw2,n\nempty,https://x.test,,,\n";
        let r = parse(chrome.as_bytes()).unwrap();
        assert_eq!(r.format, "Chrome/Edge CSV");
        assert_eq!(r.entries.len(), 2);
        assert_eq!(r.skipped, 1);
        assert_eq!(r.entries[1].title, "nameless.test");
        assert_eq!(r.entries[1].notes, "n");

        let ff = "\"url\",\"username\",\"password\",\"httpRealm\",\"formActionOrigin\",\"guid\",\"timeCreated\",\"timeLastUsed\",\"timePasswordChanged\"\n\"https://ff.test\",\"a\",\"b\",,\"\",\"{x}\",\"1600000000000\",\"1600000000000\",\"1650000000000\"\n";
        let r = parse(ff.as_bytes()).unwrap();
        assert_eq!(r.format, "Firefox CSV");
        assert_eq!(r.entries[0].password_changed, 1_650_000_000);
        assert_eq!(r.entries[0].title, "ff.test");

        let op = "Title,Url,Username,Password,OTPAuth,Favorite,Archived,Tags,Notes\nBank,https://bank.test,me,\"p,w\",otpauth://totp/x?secret=JBSWY3DPEHPK3PXP,true,false,,\"multi\nline\"\n";
        let r = parse(format!("\u{FEFF}{op}").as_bytes()).unwrap();
        assert_eq!(r.format, "1Password CSV");
        let e = &r.entries[0];
        assert_eq!(
            (e.password.as_str(), e.favorite, e.notes.as_str()),
            ("p,w", true, "multi\nline")
        );
        assert!(e.totp.starts_with("otpauth://"));

        let generic = "Account;Website;E-Mail;Passwort\n";
        assert!(
            parse(generic.as_bytes()).is_err(),
            "semicolons: one column, no password"
        );
        let generic = "Account,Website,E-Mail,Passwort,Group\nMail,mail.test,a@b,pw,Work\n";
        let r = parse(generic.as_bytes()).unwrap();
        assert_eq!(
            (
                r.format,
                r.entries[0].folder.as_str(),
                r.entries[0].username.as_str()
            ),
            ("CSV", "Work", "a@b")
        );
        assert!(parse(b"\xff\xfe").is_err());
    }

    #[test]
    fn bitwarden_csv_and_json() {
        let csv = "folder,favorite,type,name,notes,fields,reprompt,login_uri,login_username,login_password,login_totp\nSocial,1,login,Site,,,0,https://site.test,me,pw,JBSWY3DPEHPK3PXP\n,,note,My note,secret text,,0,,,,\n";
        let r = parse(csv.as_bytes()).unwrap();
        assert_eq!(r.format, "Bitwarden CSV");
        assert_eq!(r.entries.len(), 2);
        assert!(r.entries[0].favorite);
        assert_eq!(r.entries[0].folder, "Social");
        assert_eq!(r.entries[1].kind, Kind::Note);
        assert_eq!(r.entries[1].notes, "secret text");

        let json = r#"{"encrypted":false,"folders":[{"id":"f1","name":"Work"}],"items":[
          {"type":1,"name":"Git","folderId":"f1","favorite":true,"notes":"n","login":{"username":"u","password":"p","totp":null,"uris":[{"uri":"https://git.test"},{"uri":"https://git2.test"}]}},
          {"type":2,"name":"Note","notes":"body"},
          {"type":3,"name":"Card"}]}"#;
        let r = parse(json.as_bytes()).unwrap();
        assert_eq!((r.entries.len(), r.skipped), (2, 1));
        assert_eq!(r.entries[0].urls.len(), 2);
        assert_eq!(r.entries[0].folder, "Work");
        assert_eq!(r.entries[1].notes, "body");
        assert!(parse(br#"{"encrypted":true,"items":[]}"#).is_err());
    }

    #[test]
    fn merge_skips_duplicates() {
        let d = tempfile::tempdir().unwrap();
        let mut v = crate::Locked::create(
            &d.path().join("v"),
            "correct horse battery staple 42",
            crate::KdfParams::insecure_for_tests(),
        )
        .unwrap();
        let r = parse(b"name,url,username,password\na,https://a.test,u,p\na,https://a.test,u,p\nb,https://b.test,u,p\n").unwrap();
        assert_eq!(merge(&mut v, r.entries).unwrap(), (2, 1));
        let again = parse(b"name,url,username,password\na,https://a.test,u,p\n").unwrap();
        assert_eq!(merge(&mut v, again.entries).unwrap(), (0, 1));
    }
}
