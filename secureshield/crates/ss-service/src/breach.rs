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
    let bundle = agent.sigstore().load_current().ok();
    let mut owners: std::collections::HashSet<String> = bundle
        .as_ref()
        .map(|b| b.body.web.owners.iter().map(|o| o.owner.clone()).collect())
        .unwrap_or_default();
    owners.insert("Other".into());
    *lock(&shared.tracker_owners) = owners;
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

fn day_of(t: i64) -> String {
    let d = jiff::Timestamp::from_second(t).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    d.strftime("%Y-%m-%d").to_string()
}

/// `tracker_report`: counts are added to today's or yesterday's row of
/// known networks only, so no local user can grow the table at will.
pub(crate) fn tracker_report(
    store: &ss_store::Store,
    shared: &Shared,
    day: &str,
    counts: &[ss_ipc::TrackerCount],
) -> Result<Response, ss_store::StoreError> {
    let now = ss_store::now();
    if day != day_of(now) && day != day_of(now - 86_400) {
        return Ok(Response::err("day must be today or yesterday (UTC)"));
    }
    if counts.len() > 200 {
        return Ok(Response::err("too many entries"));
    }
    let known = lock(&shared.tracker_owners).clone();
    let rows: Vec<(String, u64)> = counts
        .iter()
        .filter(|c| c.count > 0)
        .map(|c| {
            let owner = if known.contains(&c.owner) {
                c.owner.clone()
            } else {
                "Other".into()
            };
            (owner, c.count.min(100_000))
        })
        .collect();
    store.add_tracker_counts(day, &rows)?;
    Ok(Response::ok("recorded"))
}

/// `tracker_stats`.
pub(crate) fn tracker_stats(
    store: &ss_store::Store,
    days: u32,
) -> Result<Response, ss_store::StoreError> {
    let since = day_of(ss_store::now() - i64::from(days.clamp(1, 400) - 1) * 86_400);
    let rows = store.tracker_counts(&since)?;
    Ok(Response {
        ok: true,
        trackers: Some(
            rows.into_iter()
                .map(|(day, owner, count)| ss_ipc::TrackerStatItem { day, owner, count })
                .collect(),
        ),
        ..Response::default()
    })
}
