//! Cloud hash reputation and k-anonymous breach lookups.
//!
//! Reputation: an in-memory Bloom filter (k = 7, ~10 bits per hash) answers
//! "certainly unknown" without touching the database; possible hits are
//! confirmed against the indexed `reputation_hashes` table. Lookups are
//! anonymous (no session) and carry only file hashes.

use crate::auth::{ClientIp, Session};
use crate::{ApiError, ApiResult, App};
use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

const K: u64 = 7;
/// Most hashes per lookup.
pub const MAX_LOOKUP: usize = 500;

/// Bloom filter over SHA-256 values (bit indices come straight from the
/// hash bytes by double hashing).
#[derive(Debug, Clone)]
pub struct Bloom {
    bits: Vec<u64>,
    m: u64,
    /// Entries inserted.
    pub len: usize,
}

impl Bloom {
    /// Sized for `n` entries.
    pub fn new(n: usize) -> Self {
        let m = (u64::try_from(n).unwrap_or(u64::MAX / 16).max(64) * 10).next_multiple_of(64);
        Self {
            bits: vec![0; usize::try_from(m / 64).unwrap_or(1)],
            m,
            len: 0,
        }
    }

    fn indices(&self, h: &[u8; 32]) -> impl Iterator<Item = u64> + '_ {
        let a = u64::from_le_bytes(h[0..8].try_into().unwrap_or_default());
        let b = u64::from_le_bytes(h[8..16].try_into().unwrap_or_default()) | 1;
        (0..K).map(move |i| a.wrapping_add(i.wrapping_mul(b)) % self.m)
    }

    /// Add a hash.
    pub fn insert(&mut self, h: &[u8; 32]) {
        let idx: Vec<u64> = self.indices(h).collect();
        for i in idx {
            self.bits[usize::try_from(i / 64).unwrap_or(0)] |= 1 << (i % 64);
        }
        self.len += 1;
    }

    /// `false` = certainly absent.
    pub fn may_contain(&self, h: &[u8; 32]) -> bool {
        self.indices(h)
            .all(|i| self.bits[usize::try_from(i / 64).unwrap_or(0)] & (1 << (i % 64)) != 0)
    }
}

/// Rebuild the filter from the table.
///
/// # Errors
/// Database errors.
pub async fn refresh_bloom(app: &Arc<App>) -> ApiResult<usize> {
    let rows = app
        .conn()
        .await?
        .query("SELECT sha256 FROM reputation_hashes", &[])
        .await?;
    let mut b = Bloom::new(rows.len());
    for r in &rows {
        if let Ok(h) = <[u8; 32]>::try_from(r.get::<_, &[u8]>(0)) {
            b.insert(&h);
        }
    }
    let n = b.len;
    *app.bloom
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(b);
    Ok(n)
}

fn level_name(l: i16) -> &'static str {
    match l {
        0 => "clean",
        1 => "suspicious",
        _ => "malicious",
    }
}

/// Level from its name.
pub fn level_of(name: &str) -> Option<i16> {
    match name {
        "clean" => Some(0),
        "suspicious" => Some(1),
        "malicious" => Some(2),
        _ => None,
    }
}

/// `POST /v1/reputation` body.
#[derive(Deserialize)]
pub struct Lookup {
    hashes: Vec<String>,
}

fn parse_hash(s: &str) -> Option<[u8; 32]> {
    hex::decode(s.trim()).ok()?.try_into().ok()
}

/// Look up file hashes. Unknown hashes are omitted from `results`.
///
/// # Errors
/// 400 malformed, 429.
pub async fn lookup(
    State(app): State<Arc<App>>,
    ClientIp(ip): ClientIp,
    Json(b): Json<Lookup>,
) -> ApiResult<Json<Value>> {
    if !app.limiter.hit(&format!("rep:{ip}"), 120, 60, app.now()) {
        return Err(ApiError::too_many());
    }
    if b.hashes.len() > MAX_LOOKUP {
        return Err(ApiError::bad(
            "too_many_hashes",
            format!("at most {MAX_LOOKUP} hashes per request"),
        ));
    }
    let parsed: Vec<[u8; 32]> = b
        .hashes
        .iter()
        .map(|h| {
            parse_hash(h).ok_or_else(|| ApiError::bad("invalid_hash", "hashes are SHA-256 hex"))
        })
        .collect::<ApiResult<_>>()?;
    let bloom = app
        .bloom
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let maybe: Vec<Vec<u8>> = parsed
        .iter()
        .filter(|h| bloom.may_contain(h))
        .map(|h| h.to_vec())
        .collect();
    let results: Vec<Value> = if maybe.is_empty() {
        Vec::new()
    } else {
        app.conn()
            .await?
            .query(
                "SELECT encode(sha256, 'hex'), level, name FROM reputation_hashes WHERE sha256 = ANY($1)",
                &[&maybe],
            )
            .await?
            .iter()
            .map(|r| json!({ "sha256": r.get::<_, String>(0), "level": level_name(r.get(1)), "name": r.get::<_, String>(2) }))
            .collect()
    };
    Ok(Json(
        json!({ "results": results, "checked": parsed.len(), "ttl": 3600 }),
    ))
}

/// `POST /v1/breach/range` body.
#[derive(Deserialize)]
pub struct Range {
    prefix: String,
}

/// k-anonymous breach lookup: the client sends the first 5 hex chars of an
/// address key and matches locally against every key in that range.
/// Premium/trial only.
///
/// # Errors
/// 400, 401, 403, 429.
pub async fn breach_range(
    State(app): State<Arc<App>>,
    s: Session,
    Json(body): Json<Range>,
) -> ApiResult<Json<Value>> {
    let prefix = body.prefix.trim().to_ascii_lowercase();
    if prefix.len() != 5 || !prefix.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(ApiError::bad(
            "invalid_prefix",
            "prefix is 5 hex characters",
        ));
    }
    if !app
        .limiter
        .hit(&format!("breach:{}", s.user_id), 300, 3600, app.now())
    {
        return Err(ApiError::too_many());
    }
    crate::license::require(&app, &s, ss_core::entitlement::Feature::BreachMonitor).await?;
    let v = u32::from_str_radix(&prefix, 16).map_err(|_| ApiError::bad("invalid_prefix", "hex"))?;
    let lo = (v << 4).to_be_bytes()[1..].to_vec();
    let hi: Option<Vec<u8>> = (v < 0xfffff).then(|| ((v + 1) << 4).to_be_bytes()[1..].to_vec());
    let rows = app
        .conn()
        .await?
        .query(
            "SELECT encode(k.key, 'hex'), k.breach_id, r.data FROM breach_keys k JOIN breach_records r ON r.id = k.breach_id \
             WHERE k.key >= $1 AND ($2::bytea IS NULL OR k.key < $2) ORDER BY k.key",
            &[&lo, &hi],
        )
        .await?;
    let mut exposures: Vec<Value> = Vec::new();
    let mut breaches = serde_json::Map::new();
    for r in &rows {
        let key: String = r.get(0);
        let id: String = r.get(1);
        breaches
            .entry(id.clone())
            .or_insert_with(|| r.get::<_, Value>(2));
        match exposures.last_mut() {
            Some(e) if e["key"] == key.as_str() => {
                if let Some(a) = e["breaches"].as_array_mut() {
                    a.push(id.into());
                }
            }
            _ => exposures.push(json!({ "key": key, "breaches": [id] })),
        }
    }
    Ok(Json(
        json!({ "exposures": exposures, "breaches": breaches }),
    ))
}

/// Seed from `signatures/hashes.json` (`[{sha256, name, level}]`). Returns rows upserted.
///
/// # Errors
/// Malformed file, database errors.
pub async fn seed_hashes(app: &App, json_text: &str, source: &str) -> Result<u64, String> {
    #[derive(Deserialize)]
    struct H {
        sha256: String,
        name: String,
        level: String,
    }
    let list: Vec<H> = serde_json::from_str(json_text).map_err(|e| e.to_string())?;
    let c = app.conn().await.map_err(|e| e.message)?;
    let mut n = 0;
    for h in list {
        let (Some(hash), Some(level)) = (parse_hash(&h.sha256), level_of(&h.level)) else {
            return Err(format!("bad entry {}", h.sha256));
        };
        n += c
            .execute(
                "INSERT INTO reputation_hashes (sha256, level, name, source, updated_at) VALUES ($1, $2, $3, $4, $5) \
                 ON CONFLICT (sha256) DO UPDATE SET level = EXCLUDED.level, name = EXCLUDED.name, \
                 source = EXCLUDED.source, updated_at = EXCLUDED.updated_at",
                &[&hash.to_vec(), &level, &h.name, &source, &app.now()],
            )
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(n)
}

/// Seed from `signatures/breaches.json` (addresses become keys here; only
/// keys are stored). Returns (breaches, keys).
///
/// # Errors
/// Malformed file, database errors.
pub async fn seed_breaches(app: &App, json_text: &str) -> Result<(usize, usize), String> {
    let src: ss_sigdb::BreachSource = serde_json::from_str(json_text).map_err(|e| e.to_string())?;
    let data = src.compile();
    let mut c = app.conn().await.map_err(|e| e.message)?;
    let tx = c.transaction().await.map_err(|e| e.to_string())?;
    for b in &data.breaches {
        let v = serde_json::to_value(b).map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO breach_records (id, data) VALUES ($1, $2) ON CONFLICT (id) DO UPDATE SET data = EXCLUDED.data",
            &[&b.id, &v],
        )
        .await
        .map_err(|e| e.to_string())?;
    }
    let mut keys = 0;
    for e in &data.exposures {
        let k = hex::decode(&e.key).map_err(|e| e.to_string())?;
        for b in &e.breaches {
            keys += tx
                .execute("INSERT INTO breach_keys (key, breach_id) VALUES ($1, $2) ON CONFLICT DO NOTHING", &[&k, b])
                .await
                .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().await.map_err(|e| e.to_string())?;
    Ok((data.breaches.len(), usize::try_from(keys).unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest;

    #[test]
    fn bloom_has_no_false_negatives_and_few_false_positives() {
        let h = |i: u32| -> [u8; 32] { sha2::Sha256::digest(i.to_le_bytes()).into() };
        let mut b = Bloom::new(10_000);
        for i in 0..10_000 {
            b.insert(&h(i));
        }
        assert!((0..10_000).all(|i| b.may_contain(&h(i))));
        let fp = (10_000..30_000).filter(|i| b.may_contain(&h(*i))).count();
        assert!(fp < 400, "false positive rate {fp}/20000");
        assert!(!Bloom::new(0).may_contain(&h(1)));
        assert_eq!(level_of("suspicious"), Some(1));
        assert_eq!(level_name(1), "suspicious");
        assert_eq!(level_of("x"), None);
    }
}
