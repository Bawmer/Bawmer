//! List lookups: domains (with all subdomains) and URL prefixes from the
//! signed signature bundle.

use crate::target::Target;
use ss_sigdb::{WebBrand, WebCategory, WebLists};
use std::collections::HashMap;

/// A list match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListHit {
    /// Category.
    pub category: WebCategory,
    /// The entry that matched (domain or URL prefix).
    pub entry: String,
}

/// Severity order when several entries match (most severe first).
pub fn severity(c: WebCategory) -> u8 {
    match c {
        WebCategory::Malware => 0,
        WebCategory::Phishing => 1,
        WebCategory::C2 => 2,
        WebCategory::Suspicious => 3,
        WebCategory::Trackers => 4,
        WebCategory::Ads => 5,
    }
}

/// Indexed lists.
#[derive(Debug, Clone, Default)]
pub struct Reputation {
    domains: HashMap<String, WebCategory>,
    urls: Vec<(String, WebCategory)>,
    brands: Vec<WebBrand>,
}

fn norm_domain(d: &str) -> Option<String> {
    let d = d.trim().trim_end_matches('.').to_ascii_lowercase();
    let ok = !d.is_empty()
        && d.len() <= 253
        && d.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == ':');
    ok.then_some(d)
}

impl Reputation {
    /// Index `lists`. Invalid entries are skipped; for duplicate domains the
    /// more severe category wins.
    pub fn new(lists: &WebLists) -> Self {
        let mut domains: HashMap<String, WebCategory> = HashMap::new();
        for e in &lists.domains {
            if let Some(d) = norm_domain(&e.domain) {
                domains
                    .entry(d)
                    .and_modify(|c| {
                        if severity(e.category) < severity(*c) {
                            *c = e.category;
                        }
                    })
                    .or_insert(e.category);
            }
        }
        let mut urls: Vec<(String, WebCategory)> = lists
            .urls
            .iter()
            .filter_map(|u| {
                let p = u.prefix.trim();
                let p = p
                    .strip_prefix("https://")
                    .or_else(|| p.strip_prefix("http://"))
                    .unwrap_or(p);
                let (host, path) = p.split_once('/').unwrap_or((p, ""));
                let host = norm_domain(host)?;
                Some((format!("{host}/{path}"), u.category))
            })
            .collect();
        // Longest prefix first, so the most specific entry is reported.
        urls.sort_by_key(|u| std::cmp::Reverse(u.0.len()));
        Self {
            domains,
            urls,
            brands: lists.brands.clone(),
        }
    }

    /// Number of (domain, URL) entries.
    pub fn len(&self) -> (usize, usize) {
        (self.domains.len(), self.urls.len())
    }

    /// Whether no list entries are loaded.
    pub fn is_empty(&self) -> bool {
        self.domains.is_empty() && self.urls.is_empty()
    }

    /// Protected brands (for the heuristics).
    pub fn brands(&self) -> &[WebBrand] {
        &self.brands
    }

    /// Most specific, most severe match for `t`.
    pub fn lookup(&self, t: &Target) -> Option<ListHit> {
        if !t.path.is_empty() {
            let hp = t.host_path();
            if let Some((p, c)) = self.urls.iter().find(|(p, _)| hp.starts_with(p.as_str())) {
                return Some(ListHit {
                    category: *c,
                    entry: p.clone(),
                });
            }
        }
        // Every parent domain (not only down to the registrable domain:
        // a list may hold a whole public suffix such as a dynamic-DNS zone).
        let mut best: Option<ListHit> = None;
        let mut h = t.host.as_str();
        loop {
            if let Some(c) = self.domains.get(h) {
                if best
                    .as_ref()
                    .is_none_or(|b| severity(*c) < severity(b.category))
                {
                    best = Some(ListHit {
                        category: *c,
                        entry: h.to_owned(),
                    });
                }
            }
            match h.split_once('.') {
                Some((_, rest)) if !rest.is_empty() && !t.is_ip => h = rest,
                _ => break,
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ss_sigdb::{WebDomain, WebUrl};

    fn lists() -> WebLists {
        WebLists {
            domains: vec![
                WebDomain {
                    domain: "Tracker.example.".into(),
                    category: WebCategory::Trackers,
                },
                WebDomain {
                    domain: "bad.tracker.example".into(),
                    category: WebCategory::Malware,
                },
                WebDomain {
                    domain: "tracker.example".into(),
                    category: WebCategory::Ads,
                },
                WebDomain {
                    domain: "dyn.example".into(),
                    category: WebCategory::Suspicious,
                },
                WebDomain {
                    domain: "bad entry!".into(),
                    category: WebCategory::Malware,
                },
            ],
            urls: vec![
                WebUrl {
                    prefix: "https://Host.example/s/phish".into(),
                    category: WebCategory::Phishing,
                },
                WebUrl {
                    prefix: "host.example/s/".into(),
                    category: WebCategory::Suspicious,
                },
            ],
            brands: vec![],
            owners: Vec::new(),
        }
    }

    #[test]
    fn domains_match_with_subdomains_and_severity() {
        let r = Reputation::new(&lists());
        assert_eq!(r.len(), (3, 2), "invalid entry skipped, duplicate merged");
        let hit = |s: &str| r.lookup(&Target::parse(s).unwrap());
        assert_eq!(
            hit("x.tracker.example").map(|h| h.category),
            Some(WebCategory::Trackers),
            "duplicate keeps the more severe (trackers over ads)"
        );
        assert_eq!(
            hit("https://a.bad.tracker.example/").unwrap(),
            ListHit {
                category: WebCategory::Malware,
                entry: "bad.tracker.example".into()
            }
        );
        assert_eq!(hit("tracker.example.org"), None);
        assert_eq!(hit("nottracker.example"), None);
        assert_eq!(
            hit("a.b.dyn.example").map(|h| h.category),
            Some(WebCategory::Suspicious)
        );
    }

    #[test]
    fn url_prefixes_most_specific_first() {
        let r = Reputation::new(&lists());
        let hit = |s: &str| r.lookup(&Target::parse(s).unwrap()).map(|h| h.category);
        assert_eq!(
            hit("http://host.example/s/phishing.html"),
            Some(WebCategory::Phishing)
        );
        assert_eq!(
            hit("http://host.example/s/other"),
            Some(WebCategory::Suspicious)
        );
        assert_eq!(hit("http://host.example/t"), None);
        assert_eq!(hit("host.example"), None, "DNS lookups ignore URL lists");
        assert!(Reputation::default().is_empty());
    }
}
