//! Phishing heuristics for addresses that are on no list.
//!
//! Each rule adds points; the total decides the verdict (≥ 70 phishing,
//! ≥ 40 suspicious). Brand rules only fire when the registrable domain is
//! *not* one of the brand's own domains, so `paypal.com` never matches
//! while `paypa1.com`, `pаypal.com` (Cyrillic а) or
//! `paypal.com.secure-login.example` do.

use crate::target::Target;
use ss_sigdb::WebBrand;

/// Score at which an address counts as phishing.
pub const PHISHING: u32 = 70;
/// Score at which an address counts as suspicious.
pub const SUSPICIOUS: u32 = 40;

/// Heuristic result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Assessment {
    /// Total score.
    pub score: u32,
    /// Human-readable reasons, most important first.
    pub reasons: Vec<String>,
    /// Imitated brand, if any.
    pub brand: Option<String>,
}

/// Top-level domains with a high share of abuse (short, cheap, or easily
/// mistaken for file names).
const RISKY_TLDS: &[&str] = &[
    "zip", "mov", "xyz", "top", "click", "country", "gq", "tk", "ml", "cf", "ga", "work",
    "support", "rest", "cam", "icu", "sbs", "cfd",
];

/// Words typical for credential-harvesting pages.
const LURE_WORDS: &[&str] = &[
    "login",
    "log-in",
    "signin",
    "sign-in",
    "verify",
    "verification",
    "account",
    "secure",
    "update",
    "unlock",
    "wallet",
    "banking",
    "password",
    "confirm",
    "suspended",
    "billing",
];

/// Map a character to the ASCII letter(s) it is commonly confused with.
#[allow(clippy::match_same_arms)] // grouped by script, not by result
fn confusable(c: char) -> Option<&'static str> {
    Some(match c {
        // Cyrillic
        'а' => "a",
        'е' | 'ё' => "e",
        'о' => "o",
        'р' => "p",
        'с' => "c",
        'у' => "y",
        'х' => "x",
        'і' | 'ї' => "i",
        'ј' => "j",
        'ѕ' => "s",
        'ԁ' => "d",
        'ӏ' => "l",
        'һ' => "h",
        'к' => "k",
        'м' => "m",
        'т' => "t",
        'в' => "b",
        'н' => "h",
        // Greek
        'ο' => "o",
        'α' => "a",
        'ν' => "v",
        'ρ' => "p",
        'ι' => "i",
        'κ' => "k",
        'τ' => "t",
        'υ' => "u",
        'ε' => "e",
        // Latin with diacritics and other look-alikes
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ą' | 'ạ' => "a",
        'è' | 'é' | 'ê' | 'ë' | 'ę' | 'ė' | 'ẹ' => "e",
        'ì' | 'í' | 'î' | 'ï' | 'ı' | 'ị' => "i",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ọ' => "o",
        'ù' | 'ú' | 'û' | 'ü' | 'ụ' => "u",
        'ç' | 'ć' | 'č' => "c",
        'ñ' | 'ń' => "n",
        'ś' | 'š' | 'ş' => "s",
        'ź' | 'ż' | 'ž' => "z",
        'ł' => "l",
        'ɡ' => "g",
        'ý' | 'ÿ' => "y",
        // Digits used as letters
        '0' => "o",
        '1' => "l",
        '3' => "e",
        '5' => "s",
        '7' => "t",
        _ => return None,
    })
}

/// ASCII "skeleton" of a label: confusable characters mapped, `rn` → `m`,
/// `vv` → `w`, `cl` → `d`, hyphens dropped.
pub fn skeleton(label: &str) -> String {
    let mut s = String::with_capacity(label.len());
    for c in label.chars() {
        match confusable(c) {
            Some(r) => s.push_str(r),
            None if c == '-' => {}
            None => s.push(c),
        }
    }
    s.replace("rn", "m").replace("vv", "w").replace("cl", "d")
}

/// Levenshtein distance, capped (returns `cap + 1` once exceeded).
fn distance(a: &str, b: &str, cap: usize) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.len().abs_diff(b.len()) > cap {
        return cap + 1;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb))
                .min(prev[j + 1] + 1)
                .min(cur[j] + 1);
        }
        if cur.iter().min().copied().unwrap_or(0) > cap {
            return cap + 1;
        }
        prev = cur;
    }
    prev[b.len()]
}

fn scripts_mixed(label: &str) -> bool {
    let latin = label.chars().any(|c| c.is_ascii_alphabetic());
    let other = label.chars().any(|c| !c.is_ascii() && c.is_alphabetic());
    latin && other
}

/// Assess `t` against `brands`.
#[allow(clippy::too_many_lines)] // one rule table
pub fn assess(t: &Target, brands: &[WebBrand]) -> Assessment {
    let mut a = Assessment::default();
    let add = |a: &mut Assessment, pts: u32, why: String| {
        a.score += pts;
        a.reasons.push(why);
    };

    // Brand imitation (strongest signal first).
    let uni_reg = idna::domain_to_unicode(&t.registrable).0;
    let reg_label = uni_reg.split('.').next().unwrap_or_default().to_owned();
    let reg_skel = skeleton(&reg_label);
    let sub_uni = idna::domain_to_unicode(t.subdomain()).0;
    let mut tokens: Vec<String> = sub_uni
        .split(['.', '-'])
        .chain(reg_label.split('-'))
        .filter(|x| !x.is_empty())
        .map(skeleton)
        .collect();
    tokens.push(skeleton(&sub_uni.replace('.', "")));
    for b in brands {
        let name = b.name.to_ascii_lowercase();
        if name.len() < 3
            || b.domains
                .iter()
                .any(|d| d.eq_ignore_ascii_case(&t.registrable))
        {
            continue;
        }
        let embedded = b.domains.iter().find(|d| {
            let d = d.to_ascii_lowercase();
            sub_uni == d
                || sub_uni.ends_with(&format!(".{d}"))
                || sub_uni.contains(&format!("{d}."))
        });
        let (pts, why) = if let Some(d) = embedded {
            (70, format!("pretends to be {d} (really {})", t.registrable))
        } else if reg_label == name {
            (
                50,
                format!("uses the name \"{name}\" on a domain that does not belong to it"),
            )
        } else if reg_skel == name {
            (75, format!("look-alike of \"{name}\" ({uni_reg})"))
        } else if name.len() >= 5 && distance(&reg_skel, &name, 1) == 1 {
            (70, format!("typo of \"{name}\" ({uni_reg})"))
        } else if tokens.iter().any(|tok| tok == &name) || reg_skel.contains(&name) {
            (
                45,
                format!("mentions \"{name}\" but belongs to {}", t.registrable),
            )
        } else {
            continue;
        };
        add(&mut a, pts, why);
        a.brand = Some(name);
        break;
    }

    if t.has_userinfo {
        add(&mut a, 35, "hides the real host behind user@".into());
    }
    if t.is_ip && !t.path.is_empty() {
        add(&mut a, 25, "uses a raw IP address instead of a name".into());
    }
    if !t.is_ip {
        if t.host.split('.').any(|l| l.starts_with("xn--")) && a.brand.is_none() {
            add(
                &mut a,
                15,
                "uses an internationalised (punycode) name".into(),
            );
        }
        if t.unicode_host.split('.').any(scripts_mixed) {
            add(&mut a, 25, "mixes alphabets in one name".into());
        }
        let depth = t.subdomain().split('.').filter(|x| !x.is_empty()).count();
        if depth >= 4 {
            add(
                &mut a,
                10,
                format!("unusually deep subdomain ({depth} levels)"),
            );
        }
        if t.host.len() > 50 {
            add(&mut a, 10, "unusually long host name".into());
        }
        if let Some(tld) = t.host.rsplit('.').next() {
            if RISKY_TLDS.contains(&tld) {
                add(
                    &mut a,
                    10,
                    format!("frequently abused top-level domain .{tld}"),
                );
            }
        }
    }
    let hay = format!("{} {}", t.host, t.path.to_ascii_lowercase());
    if let Some(w) = LURE_WORDS.iter().find(|w| hay.contains(*w)) {
        add(&mut a, 10, format!("credential lure word \"{w}\""));
        if t.scheme == "http" {
            add(&mut a, 10, "asks for credentials without HTTPS".into());
        }
    }
    if matches!(t.port, Some(p) if p != 80 && p != 443) {
        add(&mut a, 5, "non-standard port".into());
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brands() -> Vec<WebBrand> {
        vec![
            WebBrand {
                name: "paypal".into(),
                domains: vec!["paypal.com".into(), "paypal.me".into()],
            },
            WebBrand {
                name: "microsoft".into(),
                domains: vec!["microsoft.com".into(), "live.com".into()],
            },
            WebBrand {
                name: "ab".into(),
                domains: vec![],
            },
        ]
    }

    fn score(u: &str) -> Assessment {
        assess(&Target::parse(u).unwrap(), &brands())
    }

    #[test]
    fn brand_owners_and_ordinary_sites_are_clean() {
        assert!(score("https://www.paypal.com/signin").score < SUSPICIOUS);
        assert!(score("https://login.live.com/").score < SUSPICIOUS);
        assert_eq!(score("https://example.org/").score, 0);
        assert_eq!(
            score("https://about.ab.example/").brand,
            None,
            "short brands ignored"
        );
    }

    #[test]
    fn look_alikes_and_typos() {
        let a = score("https://pаypal.com/");
        assert!(a.score >= PHISHING, "{a:?}");
        assert_eq!(a.brand.as_deref(), Some("paypal"));
        assert!(score("https://paypa1.com/").score >= PHISHING);
        assert!(score("https://rnicrosoft.com/").score >= PHISHING);
        assert!(score("https://micros0ft.com/").score >= PHISHING);
        assert!(score("https://paypall.com/").score >= PHISHING, "typo");
        let foreign = score("https://paypal.xyz/");
        assert!(
            foreign.score >= SUSPICIOUS,
            "brand on a risky TLD: {foreign:?}"
        );
        assert!(score("https://paypal.co/").score >= SUSPICIOUS);
    }

    #[test]
    fn brand_in_subdomain_and_url_tricks() {
        let a = score("http://paypal.com.account-verify.example/login");
        assert!(a.score >= PHISHING, "{a:?}");
        assert!(a.reasons.iter().any(|r| r.contains("without HTTPS")));
        assert!(score("https://secure-paypal-login.example/").score >= SUSPICIOUS);
        assert!(score("http://www.google.com@192.0.2.1/x").score >= SUSPICIOUS);
        let ip = score("http://192.0.2.1:8081/webscr/login");
        assert!(ip.score >= SUSPICIOUS, "{ip:?}");
        assert!(score("https://a.b.c.d.e.example.com/").score >= 10);
    }

    #[test]
    fn skeleton_and_distance() {
        assert_eq!(skeleton("pаypаl"), "paypal");
        assert_eq!(skeleton("rnicr0soft"), "microsoft");
        assert_eq!(skeleton("my-bank"), "mybank");
        assert_eq!(distance("paypal", "paypa", 2), 1);
        assert_eq!(distance("paypal", "xxxxxxxxxx", 2), 3);
        assert_eq!(distance("abc", "abc", 1), 0);
        assert!(scripts_mixed("pаypal") && !scripts_mixed("пример") && !scripts_mixed("paypal"));
    }
}
