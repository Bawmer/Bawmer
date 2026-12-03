//! What is being checked: a URL or a bare host name, normalised.
//!
//! Hosts are kept in two forms: ASCII (punycode, lower case, no trailing
//! dot) for list lookups, and Unicode for the look-alike heuristics and for
//! display. The registrable domain ("eTLD+1") comes from the Public Suffix
//! List, so `login.paypal.com.evil.co.uk` has the registrable domain
//! `evil.co.uk`.

use std::net::IpAddr;

/// Parse errors.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TargetError {
    /// Not a URL or host name we can check.
    #[error("not a web address: {0}")]
    Invalid(String),
    /// A scheme the web shield does not handle (`mailto:`, `file:` ...).
    #[error("unsupported scheme {0}")]
    Scheme(String),
}

/// A normalised check target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// `http`, `https`, or `dns` for bare host names (DNS filter).
    pub scheme: String,
    /// ASCII host (punycode, lower case, no trailing dot).
    pub host: String,
    /// Host as Unicode (IDN decoded).
    pub unicode_host: String,
    /// Registrable domain (eTLD+1), ASCII; the host itself for IP addresses
    /// and single-label names.
    pub registrable: String,
    /// Host is an IP literal.
    pub is_ip: bool,
    /// Path + query, as given (empty for bare hosts).
    pub path: String,
    /// The URL had user info (`user@host`).
    pub has_userinfo: bool,
    /// Explicit non-default port.
    pub port: Option<u16>,
}

impl Target {
    /// Parse a URL (`http(s)://...`) or a bare host name / `host/path`.
    ///
    /// # Errors
    /// See [`TargetError`].
    pub fn parse(input: &str) -> Result<Self, TargetError> {
        let s = input.trim();
        if s.is_empty() || s.len() > 8192 {
            return Err(TargetError::Invalid(clip(s)));
        }
        let lower = s.to_ascii_lowercase();
        let with_scheme = if lower.starts_with("http://") || lower.starts_with("https://") {
            s.to_owned()
        } else if let Some((scheme, _)) = lower.split_once(':').filter(|(sc, rest)| {
            !sc.is_empty()
                && sc
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
                && !rest.chars().next().is_some_and(|c| c.is_ascii_digit())
        }) {
            return Err(TargetError::Scheme(scheme.to_owned()));
        } else {
            format!("http://{s}")
        };
        let u = url::Url::parse(&with_scheme).map_err(|_| TargetError::Invalid(clip(s)))?;
        let host = match u.host() {
            Some(url::Host::Domain(d)) => d.trim_end_matches('.').to_ascii_lowercase(),
            Some(url::Host::Ipv4(ip)) => ip.to_string(),
            Some(url::Host::Ipv6(ip)) => ip.to_string(),
            None => return Err(TargetError::Invalid(clip(s))),
        };
        if host.is_empty() {
            return Err(TargetError::Invalid(clip(s)));
        }
        let is_ip = host.parse::<IpAddr>().is_ok();
        let unicode_host = if is_ip {
            host.clone()
        } else {
            let (uni, _) = idna::domain_to_unicode(&host);
            uni
        };
        let registrable = if is_ip {
            host.clone()
        } else {
            registrable_domain(&host)
        };
        let bare = !(lower.starts_with("http://") || lower.starts_with("https://"));
        let path = match (u.path(), u.query()) {
            ("/", None) if bare => String::new(),
            (p, None) => p.to_owned(),
            (p, Some(q)) => format!("{p}?{q}"),
        };
        Ok(Self {
            scheme: if bare && path.is_empty() {
                "dns".into()
            } else {
                u.scheme().to_owned()
            },
            host,
            unicode_host,
            registrable,
            is_ip,
            path,
            has_userinfo: !u.username().is_empty() || u.password().is_some(),
            port: u.port(),
        })
    }

    /// `host/path` without scheme, for URL-prefix lists.
    pub fn host_path(&self) -> String {
        format!(
            "{}{}",
            self.host,
            if self.path.is_empty() {
                "/"
            } else {
                &self.path
            }
        )
    }

    /// The host and each parent domain down to the registrable domain:
    /// `a.b.example.com` → `a.b.example.com`, `b.example.com`, `example.com`.
    pub fn domain_chain(&self) -> Vec<&str> {
        if self.is_ip {
            return vec![&self.host];
        }
        let mut out = Vec::new();
        let mut h = self.host.as_str();
        loop {
            out.push(h);
            if h == self.registrable {
                break;
            }
            match h.split_once('.') {
                Some((_, rest)) if !rest.is_empty() => h = rest,
                _ => break,
            }
        }
        out
    }

    /// Labels of the host below the registrable domain (`a.b` for
    /// `a.b.example.com`).
    pub fn subdomain(&self) -> &str {
        if self.is_ip || self.host == self.registrable {
            ""
        } else {
            self.host
                .strip_suffix(&self.registrable)
                .map_or("", |s| s.trim_end_matches('.'))
        }
    }
}

/// eTLD+1 of an ASCII host; the host itself when it has no public suffix
/// match (single labels, unknown TLDs).
pub fn registrable_domain(host: &str) -> String {
    psl::domain_str(host).map_or_else(|| host.to_owned(), str::to_owned)
}

fn clip(s: &str) -> String {
    s.chars().take(80).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_and_hosts_are_normalised() {
        let t = Target::parse("HTTPS://Login.PayPal.com.evil.co.uk./x?y=1").unwrap();
        assert_eq!(t.host, "login.paypal.com.evil.co.uk");
        assert_eq!(t.registrable, "evil.co.uk");
        assert_eq!(t.subdomain(), "login.paypal.com");
        assert_eq!(t.path, "/x?y=1");
        assert_eq!(t.scheme, "https");
        assert_eq!(
            t.domain_chain(),
            [
                "login.paypal.com.evil.co.uk",
                "paypal.com.evil.co.uk",
                "com.evil.co.uk",
                "evil.co.uk"
            ]
        );
        let d = Target::parse("ads.example.com").unwrap();
        assert_eq!((d.scheme.as_str(), d.path.as_str()), ("dns", ""));
        assert_eq!(d.host_path(), "ads.example.com/");
        let p = Target::parse("example.com/a/b").unwrap();
        assert_eq!(
            (p.scheme.as_str(), p.host_path().as_str()),
            ("http", "example.com/a/b")
        );
    }

    #[test]
    fn idn_ip_userinfo_and_schemes() {
        let t = Target::parse("http://xn--pypal-4ve.com/").unwrap();
        assert_eq!(t.unicode_host, "pаypal.com"); // Cyrillic а
        let t = Target::parse("http://pаypal.com/").unwrap();
        assert_eq!(t.host, "xn--pypal-4ve.com");
        let ip = Target::parse("http://user:pw@192.0.2.7:8080/a").unwrap();
        assert!(ip.is_ip && ip.has_userinfo);
        assert_eq!(
            (ip.registrable.as_str(), ip.port),
            ("192.0.2.7", Some(8080))
        );
        assert_eq!(ip.domain_chain(), ["192.0.2.7"]);
        assert_eq!(Target::parse("[2001:db8::1]").unwrap().host, "2001:db8::1");
        assert_eq!(
            Target::parse("mailto:a@b.c"),
            Err(TargetError::Scheme("mailto".into()))
        );
        assert!(Target::parse("javascript:alert(1)").is_err());
        assert!(Target::parse("").is_err());
        assert!(Target::parse("http://").is_err());
        assert_eq!(Target::parse("localhost:8080").unwrap().host, "localhost");
        assert_eq!(registrable_domain("intranet"), "intranet");
    }
}
