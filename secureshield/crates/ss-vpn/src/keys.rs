//! WireGuard keys and deterministic client addresses.

use crate::cidr::Cidr4;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use boringtun::x25519::{PublicKey, StaticSecret};
use sha2::{Digest, Sha256};
use std::net::Ipv4Addr;

/// Key error.
#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    /// Not a base64 32-byte key.
    #[error("invalid WireGuard key")]
    Invalid,
    /// No randomness.
    #[error("random source failed: {0}")]
    Random(String),
}

/// A WireGuard key pair.
#[derive(Clone)]
pub struct KeyPair {
    secret: [u8; 32],
}

impl std::fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyPair")
            .field("public", &self.public_b64())
            .finish_non_exhaustive()
    }
}

impl Drop for KeyPair {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.secret);
    }
}

impl KeyPair {
    /// Fresh random key pair.
    ///
    /// # Errors
    /// No OS randomness.
    pub fn generate() -> Result<Self, KeyError> {
        let mut secret = [0u8; 32];
        getrandom::getrandom(&mut secret).map_err(|e| KeyError::Random(e.to_string()))?;
        Ok(Self::from_secret(secret))
    }

    /// From raw private key bytes.
    pub fn from_secret(mut secret: [u8; 32]) -> Self {
        // Clamp like `wg genkey` so the stored key is canonical (X25519 clamps
        // on use anyway; this keeps exported keys identical to `wg`'s).
        secret[0] &= 0b1111_1000;
        secret[31] &= 0b0111_1111;
        secret[31] |= 0b0100_0000;
        Self { secret }
    }

    /// Deterministic key from a seed string (demo gateways only).
    pub fn from_seed(seed: &str) -> Self {
        Self::from_secret(Sha256::digest(seed.as_bytes()).into())
    }

    /// Private key bytes.
    pub fn secret_bytes(&self) -> [u8; 32] {
        self.secret
    }

    /// boringtun secret.
    pub fn static_secret(&self) -> StaticSecret {
        StaticSecret::from(self.secret)
    }

    /// Public key.
    pub fn public(&self) -> PublicKey {
        PublicKey::from(&self.static_secret())
    }

    /// Public key, base64 (as in `wg` configs).
    pub fn public_b64(&self) -> String {
        STANDARD.encode(self.public().as_bytes())
    }
}

/// Decode a base64 public key.
///
/// # Errors
/// [`KeyError::Invalid`].
pub fn decode_key(b64: &str) -> Result<[u8; 32], KeyError> {
    let v = STANDARD.decode(b64.trim()).map_err(|_| KeyError::Invalid)?;
    v.try_into().map_err(|_| KeyError::Invalid)
}

/// Lower-case hex.
pub fn hex(b: &[u8]) -> String {
    use std::fmt::Write;
    b.iter()
        .fold(String::with_capacity(b.len() * 2), |mut s, x| {
            let _ = write!(s, "{x:02x}");
            s
        })
}

/// Encode a 32-byte key as base64.
pub fn encode_key(k: &[u8; 32]) -> String {
    STANDARD.encode(k)
}

/// The tunnel address of a client inside a gateway network: derived from the
/// client's public key, so client and gateway agree without a registration
/// round trip. Never the network, gateway (`.1`) or broadcast address.
pub fn client_address(public_key: &[u8; 32], net: Cidr4) -> Ipv4Addr {
    let host_bits = 32 - u32::from(net.prefix());
    let size: u64 = 1u64 << host_bits.min(32);
    let h = Sha256::digest(public_key);
    let mut first = [0u8; 8];
    first.copy_from_slice(&h[..8]);
    let n = u64::from_be_bytes(first);
    let usable = size.saturating_sub(3).max(1);
    let host = 2 + n % usable;
    let base = u64::from(u32::from(net.addr()));
    Ipv4Addr::from(u32::try_from(base + host).unwrap_or(u32::MAX))
}

/// The gateway's own address in its tunnel network (`.1`).
pub fn gateway_address(net: Cidr4) -> Ipv4Addr {
    Ipv4Addr::from(u32::from(net.addr()) + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_roundtrip_and_are_clamped() {
        let k = KeyPair::generate().unwrap();
        let pubk = decode_key(&k.public_b64()).unwrap();
        assert_eq!(&pubk, k.public().as_bytes());
        let again = KeyPair::from_secret(k.secret_bytes());
        assert_eq!(again.public_b64(), k.public_b64());
        assert_eq!(k.secret_bytes()[0] & 7, 0, "clamped");
        assert!(decode_key("short").is_err());
        assert_eq!(
            KeyPair::from_seed("x").public_b64(),
            KeyPair::from_seed("x").public_b64()
        );
        assert!(!format!("{k:?}").contains(&encode_key(&k.secret_bytes())));
    }

    #[test]
    fn client_addresses_stay_inside_and_avoid_reserved_hosts() {
        let net: Cidr4 = "100.96.0.0/16".parse().unwrap();
        for i in 0..2000u32 {
            let mut key = [0u8; 32];
            key[..4].copy_from_slice(&i.to_le_bytes());
            let a = client_address(&key, net);
            assert!(net.contains(a));
            let last = u32::from(a) & 0xffff;
            assert!((2..=0xfffe).contains(&last), "{a}");
        }
        assert_eq!(gateway_address(net), Ipv4Addr::new(100, 96, 0, 1));
        let tiny: Cidr4 = "10.0.0.0/30".parse().unwrap();
        assert_eq!(client_address(&[1; 32], tiny), Ipv4Addr::new(10, 0, 0, 2));
    }
}
