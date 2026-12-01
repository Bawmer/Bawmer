//! # ss-core
//!
//! Shared, dependency-free domain types used by every SecureShield component
//! (engine, service, desktop client, backend contracts):
//!
//! * [`verdict`] — threat levels, detection layers and how per-layer verdicts
//!   are combined into one final decision.
//! * [`entitlement`] — Free / Trial / Premium tiers, feature gates, offline
//!   license grace and the Free-tier VPN data quota.
//!
//! This crate must stay free of I/O and platform code so it can be compiled
//! into the Windows service, the Tauri UI, the Android JNI layer and the
//! backend alike.

pub mod entitlement;
pub mod verdict;

/// Product name shown in UI and logs. Kept in one place for easy rebranding.
pub const PRODUCT_NAME: &str = "SecureShield Premium";

/// Semantic version of the core contract (matches the workspace version).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
