//! # ss-webhost — native messaging host (ADR-0013)
//!
//! Started by Chrome, Edge, Firefox and Thunderbird for the SecureShield
//! extension / add-in (`com.secureshield.webhost`). Messages are framed as
//! a 4-byte native-endian length followed by UTF-8 JSON (the browsers'
//! native messaging format).
//!
//! The host is a narrow relay to the service's **user channel**: only the
//! request types below are forwarded, so a compromised page script cannot
//! reach anything else through the extension. The browser only starts the
//! host for the extension IDs listed in the host manifest; the host checks
//! the caller again ([`caller_allowed`]).
//!
//! | extension → host | service request |
//! |---|---|
//! | `{"id":1,"type":"hello"}` | – (version, protocol) |
//! | `{"id":2,"type":"check","url":"…"}` | `web_check` |
//! | `{"id":3,"type":"report","url":"…","action":"block"}` | `web_report` |
//! | `{"id":4,"type":"email","raw_b64":"…"}` | `email_scan` |
//! | `{"id":5,"type":"status"}` | `status` (web part + licence tier only) |

use serde::{Deserialize, Serialize};
use ss_ipc::{MailItem, Request, Response, WebVerdictItem};
use std::io::{self, Read, Write};

/// Native messaging host name.
pub const HOST_NAME: &str = "com.secureshield.webhost";
/// Protocol version spoken with the extension.
pub const PROTOCOL: u32 = 1;
/// Chrome/Edge extension ID (from the manifest `key`).
pub const CHROME_ID: &str = "ninmakhkmlbhlfjkknemgebialkhmibm";
/// Firefox extension ID.
pub const FIREFOX_ID: &str = "webshield@secureshield.test";
/// Thunderbird add-in ID.
pub const THUNDERBIRD_ID: &str = "mailshield@secureshield.test";
/// Largest message accepted from the extension (an e-mail as base64).
pub const MAX_IN: u32 = 36 * 1024 * 1024;
/// Largest message the browsers accept from a host.
pub const MAX_OUT: usize = 1024 * 1024;

/// A message from the extension.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Incoming {
    /// Handshake.
    Hello {
        /// Correlation id.
        #[serde(default)]
        id: u64,
    },
    /// Verdict for a URL.
    Check {
        /// Correlation id.
        #[serde(default)]
        id: u64,
        /// URL.
        url: String,
    },
    /// The extension blocked/warned/proceeded.
    Report {
        /// Correlation id.
        #[serde(default)]
        id: u64,
        /// URL.
        url: String,
        /// `block`, `warn` or `proceed`.
        action: String,
    },
    /// Analyse an e-mail (Thunderbird).
    Email {
        /// Correlation id.
        #[serde(default)]
        id: u64,
        /// Base64 of the raw message.
        raw_b64: String,
    },
    /// Web shield status.
    Status {
        /// Correlation id.
        #[serde(default)]
        id: u64,
    },
}

impl Incoming {
    fn id(&self) -> u64 {
        match self {
            Self::Hello { id }
            | Self::Check { id, .. }
            | Self::Report { id, .. }
            | Self::Email { id, .. }
            | Self::Status { id } => *id,
        }
    }

    /// The service request, or `None` for local answers.
    pub fn request(&self) -> Option<Request> {
        match self {
            Self::Hello { .. } => None,
            Self::Check { url, .. } => Some(Request::WebCheck { url: clip(url) }),
            Self::Report { url, action, .. } => Some(Request::WebReport {
                url: clip(url),
                action: action.clone(),
            }),
            Self::Email { raw_b64, .. } => Some(Request::EmailScan {
                raw_b64: raw_b64.clone(),
            }),
            Self::Status { .. } => Some(Request::Status),
        }
    }
}

fn clip(s: &str) -> String {
    s.chars().take(4096).collect()
}

/// What the extension needs from the status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[allow(clippy::struct_excessive_bools)] // independent flags on the wire
pub struct WebInfo {
    /// Licence tier.
    pub tier: String,
    /// Web shield available on this tier.
    pub available: bool,
    /// Web shield on.
    pub enabled: bool,
    /// E-mail shield on.
    pub email: bool,
    /// DNS filter running.
    pub dns_active: bool,
    /// Blocked in the last 24 hours.
    pub blocked_24h: u64,
    /// Service version.
    pub version: String,
}

/// A message to the extension.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Outgoing {
    /// Correlation id.
    pub id: u64,
    /// Success.
    pub ok: bool,
    /// Error or info text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// `hello`: protocol version.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<u32>,
    /// `check`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verdict: Option<WebVerdictItem>,
    /// `email`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mail: Option<MailItem>,
    /// `status`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web: Option<WebInfo>,
}

/// Turn a service response into the extension's answer.
pub fn translate(id: u64, r: Response) -> Outgoing {
    let web = r.status.map(|s| WebInfo {
        tier: s.license.tier,
        available: s.web.available,
        enabled: s.web.enabled,
        email: s.web.email,
        dns_active: s.web.dns_active,
        blocked_24h: s.web.blocked_24h,
        version: s.version,
    });
    Outgoing {
        id,
        ok: r.ok,
        message: r.message,
        verdict: r.web,
        mail: r.mail,
        web,
        ..Outgoing::default()
    }
}

/// Whether the process was started for one of our extensions. Chrome passes
/// `chrome-extension://<id>/`; Firefox/Thunderbird pass the manifest path
/// and the add-on id. Unknown callers are refused.
pub fn caller_allowed(args: &[String]) -> bool {
    args.iter().any(|a| {
        a.strip_prefix("chrome-extension://")
            .map(|r| r.trim_end_matches('/'))
            .is_some_and(|id| id == CHROME_ID)
            || a == FIREFOX_ID
            || a == THUNDERBIRD_ID
    }) || std::env::var_os("SS_WEBHOST_ANY_CALLER").is_some_and(|_| cfg!(debug_assertions))
}

/// Read one framed message (`None` at end of input).
///
/// # Errors
/// I/O errors or a message larger than [`MAX_IN`].
pub fn read_frame(r: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let n = u32::from_ne_bytes(len);
    if n > MAX_IN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too large",
        ));
    }
    let mut buf = vec![0u8; n as usize];
    r.read_exact(&mut buf)?;
    Ok(Some(buf))
}

/// Write one framed message.
///
/// # Errors
/// I/O errors.
pub fn write_frame(w: &mut impl Write, msg: &Outgoing) -> io::Result<()> {
    let mut body = serde_json::to_vec(msg).map_err(io::Error::other)?;
    if body.len() > MAX_OUT {
        body = serde_json::to_vec(&Outgoing {
            id: msg.id,
            ok: false,
            message: Some("answer too large".into()),
            ..Outgoing::default()
        })
        .map_err(io::Error::other)?;
    }
    let n = u32::try_from(body.len()).map_err(io::Error::other)?;
    w.write_all(&n.to_ne_bytes())?;
    w.write_all(&body)?;
    w.flush()
}

/// Answer one raw message with `call` as the service.
pub fn answer(raw: &[u8], call: &mut impl FnMut(&Request) -> io::Result<Response>) -> Outgoing {
    let msg: Incoming = match serde_json::from_slice(raw) {
        Ok(m) => m,
        Err(e) => {
            return Outgoing {
                ok: false,
                message: Some(format!("bad message: {e}")),
                ..Outgoing::default()
            }
        }
    };
    let id = msg.id();
    match msg.request() {
        None => Outgoing {
            id,
            ok: true,
            protocol: Some(PROTOCOL),
            message: Some(format!("SecureShield {}", env!("CARGO_PKG_VERSION"))),
            ..Outgoing::default()
        },
        Some(req) => match call(&req) {
            Ok(r) => translate(id, r),
            Err(e) => Outgoing {
                id,
                ok: false,
                message: Some(format!("service unavailable: {e}")),
                ..Outgoing::default()
            },
        },
    }
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !caller_allowed(&args) {
        eprintln!("{HOST_NAME}: refusing unknown caller");
        return std::process::ExitCode::from(2);
    }
    let data_dir = std::env::var_os("SS_DATA_DIR")
        .map_or_else(ss_platform::default_data_dir, std::path::PathBuf::from);
    let ep = ss_platform::ipc::Endpoint::user_for_data_dir(&data_dir, "default");
    let mut call = |req: &Request| ss_ipc::call(&ep, req);
    let stdin = io::stdin();
    let stdout = io::stdout();
    let (mut input, mut output) = (stdin.lock(), stdout.lock());
    loop {
        match read_frame(&mut input) {
            Ok(Some(raw)) => {
                let out = answer(&raw, &mut call);
                if write_frame(&mut output, &out).is_err() {
                    break;
                }
            }
            Ok(None) => break,
            Err(e) => {
                eprintln!("{HOST_NAME}: {e}");
                return std::process::ExitCode::from(1);
            }
        }
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(json: &str) -> Vec<u8> {
        let mut v = u32::try_from(json.len()).unwrap().to_ne_bytes().to_vec();
        v.extend_from_slice(json.as_bytes());
        v
    }

    #[test]
    fn framing_roundtrip_and_limits() {
        let mut input = &frame(r#"{"type":"hello","id":7}"#)[..];
        let raw = read_frame(&mut input).unwrap().unwrap();
        assert_eq!(read_frame(&mut input).unwrap(), None);
        let out = answer(&raw, &mut |_| unreachable!("hello is local"));
        assert_eq!((out.id, out.ok, out.protocol), (7, true, Some(PROTOCOL)));
        let mut buf = Vec::new();
        write_frame(&mut buf, &out).unwrap();
        let n = u32::from_ne_bytes(buf[..4].try_into().unwrap()) as usize;
        assert_eq!(n, buf.len() - 4);
        let mut big = (MAX_IN + 1).to_ne_bytes().to_vec();
        big.extend_from_slice(b"x");
        assert!(read_frame(&mut &big[..]).is_err());
    }

    #[test]
    fn only_web_requests_are_relayed() {
        let mut seen = Vec::new();
        let mut call = |r: &Request| {
            seen.push(r.clone());
            Ok(Response {
                ok: true,
                web: Some(WebVerdictItem {
                    action: "block".into(),
                    ..WebVerdictItem::default()
                }),
                ..Response::default()
            })
        };
        let out = answer(
            br#"{"type":"check","id":3,"url":"http://x.test/"}"#,
            &mut call,
        );
        assert_eq!(out.verdict.unwrap().action, "block");
        let bad = answer(br#"{"type":"pause","minutes":5}"#, &mut call);
        assert!(!bad.ok && bad.message.unwrap().contains("bad message"));
        let _ = answer(
            br#"{"type":"report","url":"http://x.test/","action":"proceed"}"#,
            &mut call,
        );
        let _ = answer(br#"{"type":"email","raw_b64":"aGk="}"#, &mut call);
        let _ = answer(br#"{"type":"status"}"#, &mut call);
        assert_eq!(seen.len(), 4);
        assert!(seen.iter().all(Request::allowed_for_user));
        let down = answer(br#"{"type":"status","id":9}"#, &mut |_| {
            Err(io::Error::other("no pipe"))
        });
        assert!(!down.ok && down.id == 9);
    }

    #[test]
    fn callers_are_checked_and_status_is_reduced() {
        assert!(caller_allowed(&[format!(
            "chrome-extension://{CHROME_ID}/"
        )]));
        assert!(caller_allowed(&[
            "/path/manifest.json".into(),
            FIREFOX_ID.into()
        ]));
        assert!(caller_allowed(&["x".into(), THUNDERBIRD_ID.into()]));
        if std::env::var_os("SS_WEBHOST_ANY_CALLER").is_none() {
            assert!(!caller_allowed(&["chrome-extension://evil/".into()]));
            assert!(!caller_allowed(&[]));
        }
        let mut st = ss_ipc::ServiceStatus::default();
        st.license.tier = "trial".into();
        st.web.enabled = true;
        st.web.blocked_24h = 3;
        let out = translate(
            1,
            Response {
                ok: true,
                status: Some(st),
                ..Response::default()
            },
        );
        let w = out.web.clone().unwrap();
        assert_eq!(
            (w.tier.as_str(), w.enabled, w.blocked_24h),
            ("trial", true, 3)
        );
        let json = serde_json::to_string(&out).unwrap();
        assert!(!json.contains("realtime") && !json.contains("vpn"));
    }

    #[test]
    fn long_answers_are_replaced() {
        let out = Outgoing {
            id: 1,
            ok: true,
            message: Some("x".repeat(MAX_OUT + 1)),
            ..Outgoing::default()
        };
        let mut buf = Vec::new();
        write_frame(&mut buf, &out).unwrap();
        assert!(buf.len() < 200);
    }
}
