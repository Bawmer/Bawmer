//! Breach monitor data in the service (master spec §3.6, ADR-0014).
//!
//! The breach catalogue, exposed address keys and exposed password hashes
//! come with the signed signature bundle. The service only answers lookups:
//! the monitored addresses live in each user's own profile (`ss-vault`
//! monitor), clients send keys, and nothing about a lookup is stored.

use crate::service::{lock, Shared};
use ss_agent::Agent;
use ss_core::entitlement::{tier_allows, Feature};
use ss_ipc::{BreachHitItem, Response, MAX_BREACH_KEYS};
use std::sync::Arc;

/// Reload the index when the signature version changed; update the tier flag.
pub(crate) fn refresh(agent: &Agent, shared: &Shared) {
    let (tier, _) = crate::vpn::license_info(agent.store());
    let version = agent.sigstore().current_version();
    let mut st = lock(&shared.breach_status);
    st.available = tier_allows(tier, Feature::BreachMonitor);
    if st.data_version == version && version.is_some() {
        return;
    }
    let data = agent
        .sigstore()
        .load_current()
        .map(|b| b.body.breaches)
        .unwrap_or_default();
    let index = ss_sigdb::BreachIndex::new(&data);
    st.catalog = index.catalog_len();
    st.passwords = data.pwned.len();
    st.data_version = version;
    *lock(&shared.breach_index) = Arc::new(index);
}

fn valid_key(k: &str) -> bool {
    k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `breach_check`.
pub(crate) fn check(shared: &Shared, keys: &[String]) -> Response {
    if !lock(&shared.breach_status).available {
        return Response::err("breach monitoring is a Premium feature");
    }
    if keys.len() > MAX_BREACH_KEYS || !keys.iter().all(|k| valid_key(k)) {
        return Response::err(format!("send up to {MAX_BREACH_KEYS} address keys"));
    }
    let index = lock(&shared.breach_index).clone();
    let mut hits = Vec::new();
    for k in keys {
        for b in index.lookup(k) {
            hits.push(BreachHitItem {
                key: k.to_ascii_lowercase(),
                id: b.id.clone(),
                name: b.name.clone(),
                domain: b.domain.clone(),
                date: b.date.clone(),
                added: b.added.clone(),
                fields: b.fields.clone(),
                accounts: b.accounts,
                description: b.description.clone(),
            });
        }
    }
    Response {
        ok: true,
        breaches: Some(hits),
        ..Response::default()
    }
}

/// `pwned_range` (no tier gate: it protects Free users' vault audit too).
pub(crate) fn pwned_range(shared: &Shared, prefix: &str) -> Response {
    if prefix.len() != 5 || !prefix.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Response::err("the prefix must be 5 hex digits");
    }
    let index = lock(&shared.breach_index).clone();
    Response {
        ok: true,
        pwned: Some(index.pwned_range(prefix)),
        ..Response::default()
    }
}
