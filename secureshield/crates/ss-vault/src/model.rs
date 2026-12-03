//! Vault entries (the plaintext inside each encrypted record).

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// What an entry holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Zeroize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Website / app login.
    #[default]
    Login,
    /// Secure note.
    Note,
}

/// One vault entry. Every field is encrypted; only the id, revision and
/// modification time are visible in the file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct Entry {
    /// Random 128-bit id (hex).
    #[serde(default)]
    pub id: String,
    /// Login or note.
    #[serde(default)]
    pub kind: Kind,
    /// Display name.
    pub title: String,
    /// User name / e-mail.
    #[serde(default)]
    pub username: String,
    /// Password.
    #[serde(default)]
    pub password: String,
    /// Website addresses (for matching and autofill).
    #[serde(default)]
    pub urls: Vec<String>,
    /// TOTP secret: base32 or an `otpauth://` URI.
    #[serde(default)]
    pub totp: String,
    /// Notes (the body of a secure note).
    #[serde(default)]
    pub notes: String,
    /// Folder name.
    #[serde(default)]
    pub folder: String,
    /// Favourite.
    #[serde(default)]
    pub favorite: bool,
    /// Created (Unix seconds).
    #[serde(default)]
    pub created: i64,
    /// Last change (Unix seconds).
    #[serde(default)]
    pub updated: i64,
    /// Last password change (Unix seconds), for the "old password" audit.
    #[serde(default)]
    pub password_changed: i64,
}

impl Entry {
    /// A login.
    #[must_use]
    pub fn login(title: &str, username: &str, password: &str, url: &str) -> Self {
        let mut e = Self::default();
        e.kind = Kind::Login;
        e.title = title.into();
        e.username = username.into();
        e.password = password.into();
        if !url.is_empty() {
            e.urls.push(url.into());
        }
        e
    }

    /// A secure note.
    #[must_use]
    pub fn note(title: &str, body: &str) -> Self {
        let mut e = Self::default();
        e.kind = Kind::Note;
        e.title = title.into();
        e.notes = body.into();
        e
    }

    /// Hosts of the entry's URLs (lower case, without `www.`).
    #[must_use]
    pub fn hosts(&self) -> Vec<String> {
        self.urls.iter().filter_map(|u| host_of(u)).collect()
    }

    /// Whether this login may be filled into a page at `page_url`: the page
    /// host equals an entry host or is a subdomain of it, and an entry saved
    /// for `https` is never offered on plain `http`.
    #[must_use]
    pub fn matches(&self, page_url: &str) -> bool {
        let Some(page) = host_of(page_url) else {
            return false;
        };
        let page_https = page_url
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("https://");
        self.urls.iter().any(|u| {
            let Some(h) = host_of(u) else { return false };
            let entry_https = !u.trim_start().to_ascii_lowercase().starts_with("http://");
            (page == h || page.ends_with(&format!(".{h}"))) && (page_https || !entry_https)
        })
    }

    /// Public summary (no secrets).
    #[must_use]
    pub fn summary(&self) -> Summary {
        Summary {
            id: self.id.clone(),
            kind: self.kind,
            title: self.title.clone(),
            username: self.username.clone(),
            urls: self.urls.clone(),
            folder: self.folder.clone(),
            favorite: self.favorite,
            has_totp: !self.totp.trim().is_empty(),
            updated: self.updated,
        }
    }
}

/// Entry without secrets (lists, autofill candidates).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    /// Id.
    pub id: String,
    /// Kind.
    pub kind: Kind,
    /// Title.
    pub title: String,
    /// User name.
    pub username: String,
    /// URLs.
    pub urls: Vec<String>,
    /// Folder.
    pub folder: String,
    /// Favourite.
    pub favorite: bool,
    /// Has a TOTP secret.
    pub has_totp: bool,
    /// Last change.
    pub updated: i64,
}

/// Host of a URL or bare domain: lower case, no port, no `www.`.
#[must_use]
pub fn host_of(url: &str) -> Option<String> {
    let s = url.trim();
    if s.is_empty() {
        return None;
    }
    let rest = s.split_once("://").map_or(s, |(scheme, r)| {
        if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
            r
        } else {
            ""
        }
    });
    let authority = rest.split(['/', '?', '#']).next()?;
    // A bare value with a non-numeric "port" is a scheme (`javascript:`, `mailto:`).
    if !s.contains("://") {
        if let Some((_, port)) = authority.rsplit_once(':') {
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
        }
    }
    let host = authority.rsplit('@').next()?;
    let host = if host.starts_with('[') {
        host.split(']').next()?.trim_start_matches('[')
    } else {
        host.split(':').next()?
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_owned();
    (!host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-.:".contains(c)))
    .then_some(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_and_matching() {
        assert_eq!(
            host_of("https://User@WWW.Example.com:8443/login?x").as_deref(),
            Some("example.com")
        );
        assert_eq!(host_of("example.org").as_deref(), Some("example.org"));
        assert_eq!(host_of("javascript:alert(1)"), None);
        assert_eq!(host_of("ftp://example.org"), None);
        let e = Entry::login("Ex", "me", "pw", "https://example.com/login");
        assert!(e.matches("https://example.com/"));
        assert!(e.matches("https://accounts.example.com/signin"));
        assert!(!e.matches("https://example.com.evil.test/"));
        assert!(!e.matches("https://notexample.com/"));
        assert!(
            !e.matches("http://example.com/"),
            "https entry never on http"
        );
        let plain = Entry::login("Router", "admin", "pw", "http://router.lan/");
        assert!(plain.matches("http://router.lan/"));
        assert!(plain.matches("https://router.lan/"));
        assert!(!Entry::note("n", "b").matches("https://example.com/"));
    }
}
