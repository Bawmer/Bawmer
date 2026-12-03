//! Time-based one-time passwords (RFC 6238 / RFC 4226).
//!
//! Secrets are stored as base32 or as an `otpauth://totp/...` URI (the
//! format of authenticator QR codes).

use crate::Error;
use hmac::{Hmac, Mac};
use zeroize::Zeroizing;

/// Hash algorithm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algorithm {
    /// HMAC-SHA1 (default; nearly all sites).
    Sha1,
    /// HMAC-SHA256.
    Sha256,
    /// HMAC-SHA512.
    Sha512,
}

/// A parsed TOTP configuration.
#[derive(Clone, PartialEq, Eq)]
pub struct Totp {
    secret: Zeroizing<Vec<u8>>,
    /// Algorithm.
    pub algorithm: Algorithm,
    /// Code length (6–8).
    pub digits: u32,
    /// Step in seconds.
    pub period: u64,
    /// Issuer (from the URI).
    pub issuer: String,
    /// Account (from the URI).
    pub account: String,
}

impl std::fmt::Debug for Totp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Totp")
            .field("algorithm", &self.algorithm)
            .field("digits", &self.digits)
            .field("period", &self.period)
            .finish_non_exhaustive()
    }
}

fn decode_b32(s: &str) -> Result<Zeroizing<Vec<u8>>, Error> {
    let mut clean: String = s
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '=')
        .collect::<String>()
        .to_ascii_uppercase();
    while !clean.len().is_multiple_of(8) {
        clean.push('=');
    }
    let out = data_encoding::BASE32
        .decode(clean.as_bytes())
        .map_err(|_| Error::Invalid("the TOTP secret is not valid base32".into()))?;
    if out.len() < 10 {
        return Err(Error::Invalid("the TOTP secret is too short".into()));
    }
    Ok(Zeroizing::new(out))
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() && s.is_char_boundary(i + 3) {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Totp {
    /// Parse base32 or an `otpauth://totp/` URI.
    ///
    /// # Errors
    /// [`Error::Invalid`] for HOTP URIs, bad base32 or out-of-range options.
    pub fn parse(s: &str) -> Result<Self, Error> {
        let s = s.trim();
        let mut t = Self {
            secret: Zeroizing::new(Vec::new()),
            algorithm: Algorithm::Sha1,
            digits: 6,
            period: 30,
            issuer: String::new(),
            account: String::new(),
        };
        let Some(rest) = s
            .get(..10)
            .filter(|p| p.eq_ignore_ascii_case("otpauth://"))
            .map(|_| &s[10..])
        else {
            t.secret = decode_b32(s)?;
            return Ok(t);
        };
        let (kind, rest) = rest.split_once('/').unwrap_or((rest, ""));
        if !kind.eq_ignore_ascii_case("totp") {
            return Err(Error::Invalid(
                "only time-based (TOTP) codes are supported".into(),
            ));
        }
        let (label, query) = rest.split_once('?').unwrap_or((rest, ""));
        let label = pct_decode(label);
        match label.split_once(':') {
            Some((i, a)) => {
                t.issuer = i.trim().into();
                t.account = a.trim().into();
            }
            None => t.account = label.trim().into(),
        }
        let mut secret = None;
        for kv in query.split('&') {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            let v = pct_decode(v);
            match k.to_ascii_lowercase().as_str() {
                "secret" => secret = Some(decode_b32(&v)?),
                "issuer" => t.issuer = v,
                "algorithm" => {
                    t.algorithm = match v.to_ascii_uppercase().as_str() {
                        "SHA1" => Algorithm::Sha1,
                        "SHA256" => Algorithm::Sha256,
                        "SHA512" => Algorithm::Sha512,
                        _ => return Err(Error::Invalid("unknown TOTP algorithm".into())),
                    }
                }
                "digits" => {
                    t.digits = v
                        .parse()
                        .ok()
                        .filter(|d| (6..=8).contains(d))
                        .ok_or_else(|| Error::Invalid("TOTP digits must be 6 to 8".into()))?;
                }
                "period" => {
                    t.period = v
                        .parse()
                        .ok()
                        .filter(|p| (1..=300).contains(p))
                        .ok_or_else(|| Error::Invalid("TOTP period must be 1 to 300 s".into()))?;
                }
                _ => {}
            }
        }
        t.secret = secret.ok_or_else(|| Error::Invalid("the TOTP URI has no secret".into()))?;
        Ok(t)
    }

    /// HOTP value for a counter.
    #[must_use]
    pub fn hotp(&self, counter: u64) -> String {
        let msg = counter.to_be_bytes();
        let mac: Vec<u8> = match self.algorithm {
            Algorithm::Sha1 => mac::<Hmac<sha1::Sha1>>(&self.secret, &msg),
            Algorithm::Sha256 => mac::<Hmac<sha2::Sha256>>(&self.secret, &msg),
            Algorithm::Sha512 => mac::<Hmac<sha2::Sha512>>(&self.secret, &msg),
        };
        let off = usize::from(mac[mac.len() - 1] & 0x0f);
        let bin = u32::from_be_bytes([mac[off] & 0x7f, mac[off + 1], mac[off + 2], mac[off + 3]]);
        let code = bin % 10u32.pow(self.digits);
        format!("{code:0width$}", width = self.digits as usize)
    }

    /// Code at Unix time `t` and the seconds it stays valid.
    #[must_use]
    pub fn at(&self, t: u64) -> (String, u64) {
        (self.hotp(t / self.period), self.period - t % self.period)
    }

    /// Code now.
    #[must_use]
    pub fn now(&self) -> (String, u64) {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.at(t)
    }
}

fn mac<M: Mac + hmac::digest::KeyInit>(key: &[u8], msg: &[u8]) -> Vec<u8> {
    let mut m =
        <M as hmac::digest::KeyInit>::new_from_slice(key).expect("HMAC takes any key length");
    m.update(msg);
    m.finalize().into_bytes().to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 6238 appendix B seeds.
    const S1: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"; // "12345678901234567890"
    const S256: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZA"; // 32 bytes
    const S512: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNA"; // 64 bytes

    #[test]
    fn rfc6238_vectors() {
        let cases: [(u64, &str, &str, &str); 6] = [
            (59, "94287082", "46119246", "90693936"),
            (1_111_111_109, "07081804", "68084774", "25091201"),
            (1_111_111_111, "14050471", "67062674", "99943326"),
            (1_234_567_890, "89005924", "91819424", "93441116"),
            (2_000_000_000, "69279037", "90698825", "38618901"),
            (20_000_000_000, "65353130", "77737706", "47863826"),
        ];
        for (alg, secret, col) in [("SHA1", S1, 1), ("SHA256", S256, 2), ("SHA512", S512, 3)] {
            let t = Totp::parse(&format!(
                "otpauth://totp/x?secret={secret}&digits=8&algorithm={alg}"
            ))
            .unwrap();
            for c in &cases {
                let want = [c.1, c.2, c.3][col - 1];
                assert_eq!(t.at(c.0).0, want, "{alg} at {}", c.0);
            }
        }
    }

    #[test]
    fn parses_uris_and_plain_secrets() {
        let t = Totp::parse("otpauth://totp/Example%20Co:alice%40example.com?secret=JBSWY3DPEHPK3PXP&issuer=Example").unwrap();
        assert_eq!(t.issuer, "Example");
        assert_eq!(t.account, "alice@example.com");
        assert_eq!((t.digits, t.period), (6, 30));
        let (code, left) = t.at(90);
        assert_eq!(code.len(), 6);
        assert_eq!(left, 30);
        assert_eq!(Totp::parse("jbsw y3dp ehpk 3pxp").unwrap().at(90).0, code);
        assert!(Totp::parse("otpauth://hotp/x?secret=JBSWY3DPEHPK3PXP").is_err());
        assert!(Totp::parse("otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&digits=12").is_err());
        assert!(Totp::parse("not base32!").is_err());
        assert!(Totp::parse("otpauth://totp/x").is_err());
        assert!(!format!("{t:?}").contains("JBSW"));
    }
}
