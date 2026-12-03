//! User settings and the final verdict for an address.

use crate::heuristics::{self, Assessment};
use crate::reputation::{ListHit, Reputation};
use crate::target::{registrable_domain, Target, TargetError};
use serde::{Deserialize, Serialize};
use ss_sigdb::{WebCategory, WebLists};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::Mutex;

/// Setting key of [`WebSettings`].
pub const SETTINGS_KEY: &str = "web.config";

/// What to do with a category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    /// Let it through.
    Allow,
    /// Let it through but warn (browser extension shows an interstitial).
    Warn,
    /// Block.
    Block,
}

/// User-changeable web shield settings.
#[allow(clippy::struct_excessive_bools)] // independent switches
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebSettings {
    /// Web shield on.
    pub enabled: bool,
    /// Local DNS filter (proxy-less blocking for every application).
    pub dns_filter: bool,
    /// Categories that are blocked.
    pub block: BTreeSet<WebCategory>,
    /// Categories that get a warning.
    pub warn: BTreeSet<WebCategory>,
    /// Phishing heuristics for unlisted addresses.
    pub heuristics: bool,
    /// Domains always allowed (with subdomains).
    pub allow_domains: Vec<String>,
    /// Domains always blocked (with subdomains).
    pub block_domains: Vec<String>,
    /// E-mail shield on.
    pub email: bool,
}

impl Default for WebSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            dns_filter: true,
            block: [WebCategory::Malware, WebCategory::Phishing, WebCategory::C2]
                .into_iter()
                .collect(),
            warn: [WebCategory::Suspicious].into_iter().collect(),
            heuristics: true,
            allow_domains: Vec::new(),
            block_domains: Vec::new(),
            email: true,
        }
    }
}

impl WebSettings {
    /// Parse stored JSON; malformed or missing values give the defaults.
    pub fn from_json(json: Option<&str>) -> Self {
        json.and_then(|j| serde_json::from_str(j).ok())
            .unwrap_or_default()
    }

    /// Serialise for storage.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }

    /// Configured action for a category.
    pub fn action(&self, c: WebCategory) -> Action {
        if self.block.contains(&c) {
            Action::Block
        } else if self.warn.contains(&c) {
            Action::Warn
        } else {
            Action::Allow
        }
    }

    /// Set the action of a category.
    pub fn set_action(&mut self, c: WebCategory, a: Action) {
        self.block.remove(&c);
        self.warn.remove(&c);
        match a {
            Action::Block => {
                self.block.insert(c);
            }
            Action::Warn => {
                self.warn.insert(c);
            }
            Action::Allow => {}
        }
    }
}

/// Why a verdict was reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Signed reputation list.
    List,
    /// Heuristics.
    Heuristic,
    /// User allow list.
    UserAllow,
    /// User block list.
    UserBlock,
    /// Nothing matched.
    Clean,
    /// Shield disabled.
    Disabled,
}

/// Verdict for one address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict {
    /// What to do.
    pub action: Action,
    /// Category, if any matched.
    pub category: Option<WebCategory>,
    /// Source.
    pub source: Source,
    /// Plain-language explanation.
    pub reason: String,
    /// Normalised host.
    pub host: String,
    /// Registrable domain.
    pub domain: String,
    /// Heuristic score (0 when not evaluated).
    pub score: u32,
}

fn in_list(list: &[String], t: &Target) -> bool {
    list.iter().any(|d| {
        let d = d.trim().trim_end_matches('.').to_ascii_lowercase();
        !d.is_empty() && (t.host == d || t.host.ends_with(&format!(".{d}")))
    })
}

const CACHE_CAP: usize = 4096;

/// The web shield: lists + heuristics + settings, with a small verdict cache.
#[derive(Debug, Default)]
pub struct Shield {
    rep: Reputation,
    settings: WebSettings,
    cache: Mutex<(HashMap<String, Verdict>, VecDeque<String>)>,
}

impl Shield {
    /// Build from lists and settings.
    pub fn new(lists: &WebLists, settings: WebSettings) -> Self {
        Self {
            rep: Reputation::new(lists),
            settings,
            cache: Mutex::default(),
        }
    }

    /// Current settings.
    pub fn settings(&self) -> &WebSettings {
        &self.settings
    }

    /// The indexed lists.
    pub fn reputation(&self) -> &Reputation {
        &self.rep
    }

    /// Verdict for a URL or host.
    ///
    /// # Errors
    /// Addresses that cannot be parsed.
    pub fn check(&self, input: &str) -> Result<Verdict, TargetError> {
        let t = Target::parse(input)?;
        Ok(self.check_target(&t))
    }

    /// Verdict for a parsed target (cached per scheme + host + path).
    pub fn check_target(&self, t: &Target) -> Verdict {
        let key = format!("{}:{}", t.scheme, t.host_path());
        if let Ok(c) = self.cache.lock() {
            if let Some(v) = c.0.get(&key) {
                return v.clone();
            }
        }
        let v = self.evaluate(t);
        if let Ok(mut c) = self.cache.lock() {
            if c.0.len() >= CACHE_CAP {
                if let Some(old) = c.1.pop_front() {
                    c.0.remove(&old);
                }
            }
            if c.0.insert(key.clone(), v.clone()).is_none() {
                c.1.push_back(key);
            }
        }
        v
    }

    fn evaluate(&self, t: &Target) -> Verdict {
        let mk = |action, category, source, reason: String, score| Verdict {
            action,
            category,
            source,
            reason,
            host: t.host.clone(),
            domain: t.registrable.clone(),
            score,
        };
        if !self.settings.enabled {
            return mk(
                Action::Allow,
                None,
                Source::Disabled,
                "web shield is off".into(),
                0,
            );
        }
        if in_list(&self.settings.allow_domains, t) {
            return mk(
                Action::Allow,
                None,
                Source::UserAllow,
                "on your allow list".into(),
                0,
            );
        }
        if in_list(&self.settings.block_domains, t) {
            return mk(
                Action::Block,
                None,
                Source::UserBlock,
                "on your block list".into(),
                0,
            );
        }
        if let Some(ListHit { category, entry }) = self.rep.lookup(t) {
            return mk(
                self.settings.action(category),
                Some(category),
                Source::List,
                format!("{} ({entry})", describe(category)),
                0,
            );
        }
        // Heuristics only for page loads, not for every DNS lookup of a
        // CDN host; bare hosts still get brand/IDN checks.
        if self.settings.heuristics {
            let Assessment { score, reasons, .. } = heuristics::assess(t, self.rep.brands());
            let category = if score >= heuristics::PHISHING {
                Some(WebCategory::Phishing)
            } else if score >= heuristics::SUSPICIOUS {
                Some(WebCategory::Suspicious)
            } else {
                None
            };
            if let Some(c) = category {
                // Heuristic phishing is never more than the user's setting
                // for the category, and never more than a warning for DNS
                // (no page to show; false positives would silently break apps).
                let mut action = self.settings.action(c);
                if t.scheme == "dns" && action == Action::Block && c != WebCategory::Phishing {
                    action = Action::Warn;
                }
                return mk(
                    action,
                    Some(c),
                    Source::Heuristic,
                    format!("{}: {}", describe(c), reasons.join("; ")),
                    score,
                );
            }
        }
        mk(
            Action::Allow,
            None,
            Source::Clean,
            "no known threat".into(),
            0,
        )
    }
}

/// Plain-language description of a category.
pub fn describe(c: WebCategory) -> &'static str {
    match c {
        WebCategory::Malware => "spreads malware",
        WebCategory::Phishing => "phishing / fake website",
        WebCategory::C2 => "malware control server",
        WebCategory::Trackers => "tracker",
        WebCategory::Ads => "advertising",
        WebCategory::Suspicious => "suspicious website",
    }
}

/// Normalise a domain typed by a user for the allow/block lists.
///
/// # Errors
/// Not a host name.
pub fn normalise_user_domain(input: &str) -> Result<String, TargetError> {
    let t = Target::parse(input)?;
    if t.host.contains(':') || t.host.is_empty() {
        return Err(TargetError::Invalid(input.chars().take(80).collect()));
    }
    let _ = registrable_domain(&t.host);
    Ok(t.host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ss_sigdb::{WebBrand, WebDomain};

    fn shield(s: WebSettings) -> Shield {
        Shield::new(
            &WebLists {
                domains: vec![
                    WebDomain {
                        domain: "malware.test".into(),
                        category: WebCategory::Malware,
                    },
                    WebDomain {
                        domain: "tracker.test".into(),
                        category: WebCategory::Trackers,
                    },
                ],
                urls: vec![],
                brands: vec![WebBrand {
                    name: "paypal".into(),
                    domains: vec!["paypal.com".into()],
                }],
                owners: Vec::new(),
            },
            s,
        )
    }

    #[test]
    fn defaults_block_threats_allow_trackers() {
        let s = shield(WebSettings::default());
        let v = s.check("http://x.malware.test/a.exe").unwrap();
        assert_eq!(
            (v.action, v.category, v.source),
            (Action::Block, Some(WebCategory::Malware), Source::List)
        );
        assert_eq!(v.domain, "malware.test");
        assert_eq!(s.check("tracker.test").unwrap().action, Action::Allow);
        let p = s.check("https://paypa1.com/login").unwrap();
        assert_eq!((p.action, p.source), (Action::Block, Source::Heuristic));
        assert!(p.score >= heuristics::PHISHING && p.reason.contains("look-alike"));
        let c = s.check("https://example.org/").unwrap();
        assert_eq!((c.action, c.source), (Action::Allow, Source::Clean));
        // cached
        assert_eq!(s.check("https://example.org/").unwrap(), c);
    }

    #[test]
    fn user_lists_categories_and_off() {
        let mut st = WebSettings {
            allow_domains: vec!["Malware.test".into()],
            block_domains: vec!["example.org".into()],
            ..WebSettings::default()
        };
        st.set_action(WebCategory::Trackers, Action::Block);
        st.set_action(WebCategory::Suspicious, Action::Allow);
        assert_eq!(st.action(WebCategory::Suspicious), Action::Allow);
        let s = shield(st.clone());
        assert_eq!(s.check("a.malware.test").unwrap().source, Source::UserAllow);
        assert_eq!(s.check("www.example.org").unwrap().action, Action::Block);
        assert_eq!(s.check("tracker.test").unwrap().action, Action::Block);
        let off = shield(WebSettings {
            enabled: false,
            ..st
        });
        assert_eq!(off.check("malware.test").unwrap().source, Source::Disabled);
        assert_eq!(WebSettings::from_json(Some("x")), WebSettings::default());
        let rt = WebSettings::from_json(Some(&WebSettings::default().to_json()));
        assert_eq!(rt, WebSettings::default());
        assert_eq!(
            normalise_user_domain(" HTTPS://Ex.org/x ").unwrap(),
            "ex.org"
        );
        assert!(normalise_user_domain("mailto:x").is_err());
    }

    #[test]
    fn cache_is_bounded() {
        let s = shield(WebSettings::default());
        for i in 0..(CACHE_CAP + 10) {
            let _ = s.check(&format!("h{i}.example.org"));
        }
        let c = s.cache.lock().unwrap();
        assert_eq!(c.0.len(), CACHE_CAP);
        assert_eq!(c.1.len(), CACHE_CAP);
    }
}
