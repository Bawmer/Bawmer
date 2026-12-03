//! RFC 6238 TOTP (SHA-1, 30 s, 6 digits) for account 2FA.

use hmac::{Hmac, Mac};

/// New random secret (base32, 160 bits).
pub fn new_secret() -> String {
    data_encoding::BASE32_NOPAD.encode(&crate::random::<20>())
}

fn code(key: &[u8], step: u64) -> Option<u32> {
    let mut mac = Hmac::<sha1::Sha1>::new_from_slice(key).ok()?;
    mac.update(&step.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let off = usize::from(h[19] & 0x0f);
    let bin = u32::from_be_bytes([h[off] & 0x7f, h[off + 1], h[off + 2], h[off + 3]]);
    Some(bin % 1_000_000)
}

/// The code for `secret` at Unix time `now` (for tests and clients).
pub fn code_at(secret: &str, now: i64) -> Option<String> {
    let key = data_encoding::BASE32_NOPAD.decode(secret.as_bytes()).ok()?;
    let step = u64::try_from(now / 30).ok()?;
    code(&key, step).map(|c| format!("{c:06}"))
}

/// Check `input` against `secret` (±1 step). Returns the matched step, which
/// must be greater than `last_step` (a code is accepted only once).
pub fn verify(secret: &str, input: &str, now: i64, last_step: i64) -> Option<i64> {
    let input = input.trim().replace(' ', "");
    if input.len() != 6 || !input.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let want: u32 = input.parse().ok()?;
    let key = data_encoding::BASE32_NOPAD.decode(secret.as_bytes()).ok()?;
    let cur = now / 30;
    for step in [cur - 1, cur, cur + 1] {
        if step <= last_step {
            continue;
        }
        if code(&key, u64::try_from(step).ok()?) == Some(want) {
            return Some(step);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6238_vectors_and_replay() {
        // RFC 6238 appendix B, SHA-1 key "12345678901234567890" (8 digits there;
        // the last 6 digits are the 6-digit code).
        let secret = data_encoding::BASE32_NOPAD.encode(b"12345678901234567890");
        assert_eq!(code_at(&secret, 59).unwrap(), "287082");
        assert_eq!(code_at(&secret, 1_111_111_109).unwrap(), "081804");
        assert_eq!(code_at(&secret, 2_000_000_000).unwrap(), "279037");
        let now = 1_111_111_109;
        let step = verify(&secret, "081 804", now, 0).unwrap();
        assert_eq!(verify(&secret, "081804", now, step), None, "used once");
        assert_eq!(
            verify(&secret, "081804", now + 30, 0),
            Some(step),
            "one step of drift"
        );
        assert_eq!(verify(&secret, "081804", now + 90, 0), None);
        assert_eq!(verify(&secret, "12345", now, 0), None);
        assert_eq!(verify("not base32!", "123456", now, 0), None);
        assert_eq!(new_secret().len(), 32);
    }
}
