//! SecureShield shared core for Android (master spec §3.9, ADR-0017).
//!
//! The Kotlin app loads `libss_mobile.so` and talks to one process-wide
//! [`core::Core`] through the JSON-in/JSON-out functions in [`jni`]. The scan
//! engine, signature verification, web shield, DNS filter, WireGuard client,
//! account agent and anti-theft verification are the same code as on the
//! desktop.

pub mod core;
pub mod dnsfilter;
pub mod jni;
pub mod packet;
#[cfg(unix)]
pub mod vpn;
