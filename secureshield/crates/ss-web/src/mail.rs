//! E-mail shield: analyse one RFC 5322 message.
//!
//! - **Attachments** (also inside nested messages) go to the malware engine
//!   through a callback; risky file types and double extensions are flagged.
//! - **Links** in text and HTML bodies are checked by the web shield; an
//!   HTML link whose visible text names a different domain than its target
//!   is flagged.
//! - **Headers**: display-name spoofing, Reply-To redirection,
//!   failed SPF/DKIM/DMARC, look-alike sender domains, urgency lures.

use crate::heuristics;
use crate::policy::{Action, Shield};
use crate::target::Target;
use mail_parser::{MessageParser, MimeHeaders};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ss_sigdb::WebCategory;

/// Overall verdict for a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MailVerdict {
    /// Nothing found.
    Clean,
    /// Suspicious indicators.
    Suspicious,
    /// Phishing.
    Phishing,
    /// Malware attachment or malware link.
    Malicious,
}

/// One attachment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentReport {
    /// File name (or `(unnamed)`).
    pub name: String,
    /// Size in bytes.
    pub size: u64,
    /// Hex SHA-256.
    pub sha256: String,
    /// Detection name from the engine.
    pub threat: Option<String>,
    /// Risky type or double extension.
    pub risky: Option<String>,
}

/// One link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkReport {
    /// Target URL.
    pub url: String,
    /// Web shield action.
    pub action: Action,
    /// Category, if any.
    pub category: Option<WebCategory>,
    /// Explanation.
    pub reason: String,
}

/// Analysis result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailReport {
    /// Subject.
    pub subject: String,
    /// Sender address.
    pub from: String,
    /// Verdict.
    pub verdict: MailVerdict,
    /// Indicator score (phishing heuristics).
    pub score: u32,
    /// Indicators found, plain language.
    pub indicators: Vec<String>,
    /// Attachments.
    pub attachments: Vec<AttachmentReport>,
    /// Links that are not clean (all links are checked).
    pub links: Vec<LinkReport>,
    /// Number of links checked.
    pub links_checked: usize,
}

/// Errors.
#[derive(Debug, thiserror::Error)]
pub enum MailError {
    /// Not a parseable message.
    #[error("not an e-mail message")]
    Unparseable,
    /// Larger than the limit.
    #[error("message larger than {0} MiB")]
    TooLarge(usize),
}

/// Largest message analysed.
pub const MAX_MESSAGE: usize = 64 * 1024 * 1024;
const MAX_LINKS: usize = 300;
/// Nested messages (forwarded as attachment) analysed this deep; deeper
/// nesting is itself an indicator (audit B-05).
const MAX_DEPTH: usize = 8;

const RISKY_EXT: &[&str] = &[
    "exe", "scr", "com", "pif", "bat", "cmd", "js", "jse", "vbs", "vbe", "wsf", "wsh", "hta",
    "ps1", "lnk", "iso", "img", "vhd", "vhdx", "jar", "msi", "msix", "appx", "cpl", "reg", "docm",
    "xlsm", "pptm", "one", "url", "svg",
];
const DOC_EXT: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "jpg", "jpeg", "png", "txt", "zip", "rtf", "csv",
];
const LURE_SUBJECT: &[&str] = &[
    "urgent",
    "suspended",
    "verify",
    "password",
    "unusual sign-in",
    "invoice",
    "payment",
    "action required",
    "locked",
    "dringend",
    "gesperrt",
    "bestätigen",
    "rechnung",
    "konto",
];

fn ext(name: &str) -> Option<String> {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())
}

/// Risky attachment type, with the reason.
pub fn risky_attachment(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    let e = ext(&lower)?;
    if RISKY_EXT.contains(&e.as_str()) {
        let stem = lower.trim_end_matches(&format!(".{e}"));
        if ext(stem).is_some_and(|inner| DOC_EXT.contains(&inner.as_str())) {
            return Some(format!("disguised file type (double extension .{e})"));
        }
        return Some(format!("executable or script attachment (.{e})"));
    }
    if lower.contains('\u{202e}') {
        return Some("file name uses right-to-left override".into());
    }
    None
}

/// URLs in plain text.
fn text_links(text: &str, out: &mut Vec<(String, Option<String>)>) {
    for (i, _) in text.match_indices("http") {
        let rest = &text[i..];
        if !(rest.starts_with("http://") || rest.starts_with("https://")) {
            continue;
        }
        let end = rest
            .find(|c: char| c.is_whitespace() || "<>\"'()[]{}|\\^`".contains(c))
            .unwrap_or(rest.len());
        let u = rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
        if u.len() > "https://".len() {
            out.push((u.to_owned(), None));
        }
    }
}

/// `href` targets in HTML with the visible link text.
fn html_links(html: &str, out: &mut Vec<(String, Option<String>)>) {
    let lower = html.to_ascii_lowercase();
    let mut pos = 0;
    while let Some(i) = lower[pos..].find("href") {
        let at = pos + i + 4;
        pos = at;
        let after = lower[at..].trim_start();
        let Some(after_eq) = after.strip_prefix('=') else {
            continue;
        };
        let skip = lower.len() - after_eq.len();
        let v = &html[skip..];
        let v_trim = v.trim_start();
        let start = skip + (v.len() - v_trim.len());
        let (url, end) = if let Some(q @ ('"' | '\'')) = v_trim.chars().next() {
            let body = &html[start + 1..];
            let Some(e) = body.find(q) else { continue };
            (body[..e].to_owned(), start + 1 + e)
        } else {
            let e = v_trim
                .find(|c: char| c.is_whitespace() || c == '>')
                .unwrap_or(v_trim.len());
            (v_trim[..e].to_owned(), start + e)
        };
        let url = url.replace("&amp;", "&");
        // visible text up to </a>
        let text = lower[end..].find('>').and_then(|gt| {
            let t0 = end + gt + 1;
            lower[t0..]
                .find("</a")
                .map(|close| strip_tags(&html[t0..t0 + close]))
        });
        let ul = url.to_ascii_lowercase();
        if ul.starts_with("http://") || ul.starts_with("https://") {
            out.push((url, text));
        }
        pos = end.max(pos);
    }
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' => tag = false,
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Domain that a link text claims (`www.paypal.com`, `https://bank.de/x`).
fn claimed_domain(text: &str) -> Option<String> {
    let t = text.trim();
    if t.contains(' ') || !t.contains('.') || t.len() > 200 {
        return None;
    }
    let t = Target::parse(t).ok()?;
    let tld_ok = t.host.rsplit('.').next().is_some_and(|l| {
        l.len() >= 2 && (l.chars().all(|c| c.is_ascii_alphabetic()) || l.starts_with("xn--"))
    });
    (!t.is_ip && tld_ok && t.host.contains('.')).then_some(t.registrable)
}

fn addr_domain(a: &str) -> Option<String> {
    a.rsplit_once('@').map(|(_, d)| {
        crate::target::registrable_domain(&d.trim().trim_end_matches('>').to_ascii_lowercase())
    })
}

struct Ctx<'a, F: FnMut(&str, &[u8]) -> Option<String>> {
    shield: &'a Shield,
    scan: F,
    report: MailReport,
    links: Vec<(String, Option<String>)>,
    too_deep: bool,
}

fn walk<F: FnMut(&str, &[u8]) -> Option<String>>(
    msg: &mail_parser::Message<'_>,
    ctx: &mut Ctx<'_, F>,
    depth: usize,
) {
    for i in 0..msg.text_body_count() {
        if let Some(t) = msg.body_text(i) {
            text_links(&t, &mut ctx.links);
        }
    }
    for i in 0..msg.html_body_count() {
        if let Some(h) = msg.body_html(i) {
            // body_html of a text-only message is generated HTML; links are
            // the same, so duplicates are removed later.
            html_links(&h, &mut ctx.links);
        }
    }
    for part in msg.attachments() {
        if let Some(inner) = part.message() {
            if depth < MAX_DEPTH {
                walk(inner, ctx, depth + 1);
                continue;
            }
            ctx.too_deep = true;
        }
        let name = part.attachment_name().unwrap_or("(unnamed)").to_owned();
        let data = part.contents();
        let threat = (ctx.scan)(&name, data);
        ctx.report.attachments.push(AttachmentReport {
            risky: risky_attachment(&name),
            size: data.len() as u64,
            sha256: hex::encode(Sha256::digest(data)),
            threat,
            name,
        });
    }
}

/// Analyse a raw message. `scan(name, bytes)` returns a detection name for
/// a malicious attachment.
///
/// # Errors
/// See [`MailError`].
#[allow(clippy::too_many_lines)] // one pass over all indicators
pub fn analyse<F: FnMut(&str, &[u8]) -> Option<String>>(
    raw: &[u8],
    shield: &Shield,
    scan: F,
) -> Result<MailReport, MailError> {
    if raw.len() > MAX_MESSAGE {
        return Err(MailError::TooLarge(MAX_MESSAGE >> 20));
    }
    let msg = MessageParser::default()
        .parse(raw)
        .filter(|m| m.from().is_some() || m.subject().is_some() || m.attachment_count() > 0)
        .ok_or(MailError::Unparseable)?;
    let from = msg.from().and_then(|a| a.first());
    let from_addr = from
        .and_then(|a| a.address())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let from_name = from.and_then(|a| a.name()).unwrap_or_default().to_owned();
    let mut ctx = Ctx {
        shield,
        scan,
        report: MailReport {
            subject: msg.subject().unwrap_or_default().to_owned(),
            from: from_addr.clone(),
            verdict: MailVerdict::Clean,
            score: 0,
            indicators: Vec::new(),
            attachments: Vec::new(),
            links: Vec::new(),
            links_checked: 0,
        },
        links: Vec::new(),
        too_deep: false,
    };
    walk(&msg, &mut ctx, 0);
    let mut score = 0u32;
    let mut ind: Vec<String> = Vec::new();
    let add = |pts: u32, why: String, score: &mut u32, ind: &mut Vec<String>| {
        *score += pts;
        ind.push(why);
    };
    let from_domain = addr_domain(&from_addr);
    if ctx.too_deep {
        add(
            heuristics::SUSPICIOUS,
            format!("messages nested more than {MAX_DEPTH} levels deep (not fully checked)"),
            &mut score,
            &mut ind,
        );
    }

    // Display name pretending to be another address or brand.
    if let Some(fd) = &from_domain {
        if let Some(claimed) = from_name
            .split_whitespace()
            .find(|w| w.contains('@'))
            .and_then(|w| {
                addr_domain(
                    w.trim_matches(|c| c == '<' || c == '>' || c == '"' || c == '(' || c == ')'),
                )
            })
        {
            if &claimed != fd {
                add(
                    35,
                    format!("sender name shows {claimed}, but the mail comes from {fd}"),
                    &mut score,
                    &mut ind,
                );
            }
        }
        let name_l = from_name.to_ascii_lowercase();
        if let Some(b) = ctx.shield.reputation().brands().iter().find(|b| {
            b.name.len() >= 4
                && name_l
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|w| w == b.name)
                && !b.domains.iter().any(|d| d.eq_ignore_ascii_case(fd))
        }) {
            add(
                30,
                format!(
                    "sender name says \"{}\", but the mail comes from {fd}",
                    b.name
                ),
                &mut score,
                &mut ind,
            );
        }
        if let Ok(t) = Target::parse(fd) {
            let a = heuristics::assess(&t, ctx.shield.reputation().brands());
            if a.brand.is_some() && a.score >= heuristics::SUSPICIOUS {
                add(
                    a.score.min(70),
                    format!("sender domain {fd}: {}", a.reasons.join("; ")),
                    &mut score,
                    &mut ind,
                );
            }
        }
        if let Some(rt) = msg
            .reply_to()
            .and_then(|a| a.first())
            .and_then(|a| a.address())
        {
            if let Some(rd) = addr_domain(rt).filter(|rd| rd != fd) {
                add(
                    15,
                    format!("replies go to {rd}, not to the sender's domain {fd}"),
                    &mut score,
                    &mut ind,
                );
            }
        }
    }
    let auth: String = msg
        .headers_raw()
        .filter(|(n, _)| n.eq_ignore_ascii_case("Authentication-Results"))
        .map(|(_, v)| v.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    for (k, pts) in [("dmarc=fail", 30), ("spf=fail", 15), ("dkim=fail", 15)] {
        if auth.contains(k) {
            add(
                pts,
                format!("sender authentication failed ({k})"),
                &mut score,
                &mut ind,
            );
        }
    }
    let subj = ctx.report.subject.to_lowercase();
    if let Some(w) = LURE_SUBJECT.iter().find(|w| subj.contains(*w)) {
        add(
            10,
            format!("pressure word in subject (\"{w}\")"),
            &mut score,
            &mut ind,
        );
    }

    // Links.
    let mut seen = std::collections::HashSet::new();
    let mut worst = MailVerdict::Clean;
    let links = std::mem::take(&mut ctx.links);
    for (url, text) in links
        .into_iter()
        .filter(|(u, _)| seen.insert(u.clone()))
        .take(MAX_LINKS)
    {
        ctx.report.links_checked += 1;
        let Ok(t) = Target::parse(&url) else { continue };
        if let Some(cd) = text.as_deref().and_then(claimed_domain) {
            if cd != t.registrable {
                add(
                    30,
                    format!(
                        "link text shows {cd}, but the link goes to {}",
                        t.registrable
                    ),
                    &mut score,
                    &mut ind,
                );
            }
        }
        let v = ctx.shield.check_target(&t);
        if v.action != Action::Allow || v.category.is_some() {
            let link_verdict = match v.category {
                Some(WebCategory::Malware | WebCategory::C2) if v.action == Action::Block => {
                    MailVerdict::Malicious
                }
                Some(WebCategory::Phishing) if v.action == Action::Block => MailVerdict::Phishing,
                Some(WebCategory::Trackers | WebCategory::Ads) => MailVerdict::Clean,
                Some(_) | None => MailVerdict::Suspicious,
            };
            worst = worst.max(link_verdict);
            if link_verdict != MailVerdict::Clean {
                ctx.report.links.push(LinkReport {
                    url: url.chars().take(500).collect(),
                    action: v.action,
                    category: v.category,
                    reason: v.reason,
                });
            }
        }
    }

    // Attachments.
    for a in &ctx.report.attachments {
        if let Some(t) = &a.threat {
            worst = MailVerdict::Malicious;
            ind.push(format!("attachment {} is malware ({t})", a.name));
        } else if let Some(r) = &a.risky {
            let pts = if r.starts_with("disguised") { 45 } else { 25 };
            add(
                pts,
                format!("attachment {}: {r}", a.name),
                &mut score,
                &mut ind,
            );
        }
    }
    let by_score = if score >= heuristics::PHISHING {
        MailVerdict::Phishing
    } else if score >= heuristics::SUSPICIOUS {
        MailVerdict::Suspicious
    } else {
        MailVerdict::Clean
    };
    ctx.report.verdict = worst.max(by_score);
    ctx.report.score = score;
    ctx.report.indicators = ind;
    Ok(ctx.report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::WebSettings;
    use ss_sigdb::{WebBrand, WebDomain, WebLists};

    fn shield() -> Shield {
        Shield::new(
            &WebLists {
                domains: vec![
                    WebDomain {
                        domain: "phish.test".into(),
                        category: WebCategory::Phishing,
                    },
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
            WebSettings::default(),
        )
    }

    fn eicar_scan(_: &str, d: &[u8]) -> Option<String> {
        d.windows(8)
            .any(|w| w == b"EICAR-ST")
            .then(|| "EICAR-Test-File".to_owned())
    }

    const CLEAN: &str = "From: Alice <alice@example.org>\r\nTo: bob@example.net\r\nSubject: Lunch\r\nMessage-ID: <1@example.org>\r\nContent-Type: text/plain\r\n\r\nSee https://example.org/menu and http://tracker.test/pixel.\r\n";

    #[test]
    fn clean_mail_is_clean() {
        let r = analyse(CLEAN.as_bytes(), &shield(), eicar_scan).unwrap();
        assert_eq!(r.verdict, MailVerdict::Clean, "{r:?}");
        assert_eq!(
            (r.subject.as_str(), r.from.as_str()),
            ("Lunch", "alice@example.org")
        );
        assert_eq!(r.links_checked, 2);
        assert!(r.links.is_empty() && r.indicators.is_empty());
        assert!(analyse(b"\x00\x01garbage", &shield(), eicar_scan).is_err());
    }

    #[test]
    fn phishing_mail_with_spoofed_sender_and_masked_link() {
        let m = "From: \"PayPal Service <service@paypal.com>\" <alerts@paypa1-secure.example>\r\n\
Reply-To: help@other.example\r\n\
Authentication-Results: mx.example.net; spf=fail smtp.mailfrom=paypa1-secure.example; dmarc=fail\r\n\
Subject: Urgent: your account is suspended\r\n\
MIME-Version: 1.0\r\n\
Content-Type: text/html; charset=utf-8\r\n\r\n\
<p>Please <a href=\"https://login.phish.test/x?a=1&amp;b=2\">www.paypal.com</a> now.</p>\r\n";
        let r = analyse(m.as_bytes(), &shield(), eicar_scan).unwrap();
        assert_eq!(r.verdict, MailVerdict::Phishing, "{r:#?}");
        let all = r.indicators.join("\n");
        for needle in [
            "shows paypal.com",
            "says \"paypal\"",
            "replies go to other.example",
            "dmarc=fail",
            "spf=fail",
            "link text shows paypal.com",
            "pressure word",
        ] {
            assert!(all.contains(needle), "missing {needle}: {all}");
        }
        assert_eq!(r.links.len(), 1);
        assert_eq!(r.links[0].url, "https://login.phish.test/x?a=1&b=2");
        assert_eq!(r.links[0].category, Some(WebCategory::Phishing));
    }

    #[test]
    fn malware_attachment_and_nested_message() {
        let eicar = String::from_utf8(ss_sigdb_eicar()).unwrap();
        let inner = format!("From: x@example.org\r\nSubject: inner\r\nContent-Type: multipart/mixed; boundary=I\r\n\r\n--I\r\nContent-Type: text/plain\r\n\r\nhi http://malware.test/a\r\n--I\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"eicar.com\"\r\n\r\n{eicar}\r\n--I--\r\n");
        let m = format!("From: Bob <bob@example.org>\r\nSubject: Fwd\r\nContent-Type: multipart/mixed; boundary=O\r\n\r\n--O\r\nContent-Type: text/plain\r\n\r\nsee attached\r\n--O\r\nContent-Type: message/rfc822\r\n\r\n{inner}\r\n--O\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"invoice.pdf.exe\"\r\nContent-Transfer-Encoding: base64\r\n\r\nTVqQAAMAAAAEAAAA\r\n--O--\r\n");
        let r = analyse(m.as_bytes(), &shield(), eicar_scan).unwrap();
        assert_eq!(r.verdict, MailVerdict::Malicious, "{r:#?}");
        let names: Vec<&str> = r.attachments.iter().map(|a| a.name.as_str()).collect();
        assert!(
            names.contains(&"eicar.com") && names.contains(&"invoice.pdf.exe"),
            "{names:?}"
        );
        let e = r
            .attachments
            .iter()
            .find(|a| a.name == "eicar.com")
            .unwrap();
        assert_eq!(e.threat.as_deref(), Some("EICAR-Test-File"));
        let d = r
            .attachments
            .iter()
            .find(|a| a.name == "invoice.pdf.exe")
            .unwrap();
        assert!(d.risky.as_deref().unwrap().starts_with("disguised"));
        assert_eq!(d.size, 12);
        assert!(r
            .links
            .iter()
            .any(|l| l.category == Some(WebCategory::Malware)));
    }

    fn ss_sigdb_eicar() -> Vec<u8> {
        // Assembled at run time so the source file itself is not detected.
        let mut v = b"X5O!P%@AP[4\\PZX54(P^)7CC)7}$".to_vec();
        v.extend_from_slice(b"EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*");
        v
    }

    #[test]
    fn helpers() {
        assert_eq!(
            risky_attachment("setup.EXE").unwrap(),
            "executable or script attachment (.exe)"
        );
        assert!(risky_attachment("photo.jpg").is_none());
        assert!(risky_attachment("x\u{202e}gpj.exe").is_some());
        assert!(risky_attachment("noext").is_none());
        let mut v = Vec::new();
        text_links(
            "go to https://a.example/x. or (http://b.example/y), not httpx://c",
            &mut v,
        );
        let urls: Vec<&str> = v.iter().map(|(u, _)| u.as_str()).collect();
        assert_eq!(urls, ["https://a.example/x", "http://b.example/y"]);
        let mut h = Vec::new();
        html_links("<a class=x HREF='https://a.example/'><b>Click</b> here</a><a href=http://b.example/z>b.example</a><a href=\"mailto:x@y\">m</a>", &mut h);
        assert_eq!(
            h,
            [
                (
                    "https://a.example/".to_owned(),
                    Some("Click here".to_owned())
                ),
                (
                    "http://b.example/z".to_owned(),
                    Some("b.example".to_owned())
                )
            ]
        );
        assert_eq!(claimed_domain("www.PayPal.com"), Some("paypal.com".into()));
        assert_eq!(claimed_domain("Click here"), None);
        assert_eq!(claimed_domain("v1.2"), None);
    }

    /// Wrap `inner` as a message/rfc822 attachment `n` times.
    fn nest(inner: &str, n: usize) -> String {
        let mut m = inner.to_owned();
        for i in 0..n {
            m = format!(
                "From: a{i}@example.org\r\nSubject: fwd {i}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b{i}\"\r\n\r\n--b{i}\r\nContent-Type: text/plain\r\n\r\nsee attached\r\n--b{i}\r\nContent-Type: message/rfc822\r\nContent-Disposition: attachment\r\n\r\n{m}\r\n--b{i}--\r\n"
            );
        }
        m
    }

    #[test]
    fn nested_messages_are_followed_and_deep_nesting_is_flagged() {
        let payload = "From: x@example.org\r\nSubject: inner\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"z\"\r\n\r\n--z\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"p.bin\"\r\nContent-Transfer-Encoding: base64\r\n\r\nRVZJTC1QQVlMT0FE\r\n--z--\r\n";
        let scan = |_: &str, d: &[u8]| (d == b"EVIL-PAYLOAD").then(|| "Test.Evil".to_owned());
        let shield = shield();
        let r = analyse(nest(payload, 6).as_bytes(), &shield, scan).unwrap();
        assert!(
            r.attachments
                .iter()
                .any(|a| a.threat.as_deref() == Some("Test.Evil")),
            "payload 6 levels down is decoded and scanned: {:?}",
            r.attachments
        );
        let deep = analyse(nest(payload, 12).as_bytes(), &shield, scan).unwrap();
        assert!(
            deep.indicators.iter().any(|i| i.contains("nested")),
            "{:?}",
            deep.indicators
        );
        assert_ne!(deep.verdict, MailVerdict::Clean);
    }
}
