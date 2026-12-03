//! Connection pool, embedded migrations, retention purges.

use crate::{ApiResult, App};

/// Migrations in order (version, SQL).
const MIGRATIONS: &[(i32, &str)] = &[
    (1, include_str!("../migrations/0001_init.sql")),
    (2, include_str!("../migrations/0002_antitheft.sql")),
];

/// Pool from a `postgres://` URL.
///
/// # Errors
/// Unparsable URL.
pub fn pool(url: &str) -> Result<deadpool_postgres::Pool, String> {
    let pg: tokio_postgres::Config = url.parse().map_err(|e| format!("database URL: {e}"))?;
    let mgr = deadpool_postgres::Manager::from_config(
        pg,
        tokio_postgres::NoTls,
        deadpool_postgres::ManagerConfig {
            recycling_method: deadpool_postgres::RecyclingMethod::Fast,
        },
    );
    deadpool_postgres::Pool::builder(mgr)
        .max_size(16)
        .build()
        .map_err(|e| e.to_string())
}

/// Apply pending migrations in one transaction each. Returns the schema version.
///
/// # Errors
/// Database errors.
pub async fn migrate(app: &App) -> ApiResult<i32> {
    let mut c = app.conn().await?;
    c.batch_execute(
        "CREATE TABLE IF NOT EXISTS schema_migrations (version INT PRIMARY KEY, applied_at BIGINT NOT NULL)",
    )
    .await?;
    let mut current: i32 = c
        .query_one(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            &[],
        )
        .await?
        .get(0);
    for (v, sql) in MIGRATIONS {
        if *v <= current {
            continue;
        }
        let tx = c.transaction().await?;
        tx.batch_execute(sql).await?;
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES ($1, $2)",
            &[v, &app.now()],
        )
        .await?;
        tx.commit().await?;
        current = *v;
    }
    Ok(current)
}

/// Retention (data model): expired sessions, webhook ids after 30 days,
/// telemetry after 90 days, audit log after a year.
///
/// # Errors
/// Database errors.
pub async fn purge(app: &App) -> ApiResult<u64> {
    let c = app.conn().await?;
    let now = app.now();
    let mut n = c
        .execute("DELETE FROM sessions WHERE expires_at < $1", &[&now])
        .await?;
    n += c
        .execute(
            "DELETE FROM webhook_events WHERE received_at < $1",
            &[&(now - 30 * 86_400)],
        )
        .await?;
    n += c
        .execute(
            "DELETE FROM telemetry_events WHERE day < (to_timestamp($1::bigint) AT TIME ZONE 'UTC')::date - 90",
            &[&now],
        )
        .await?;
    // Devices unused for 180 days (their sessions go with them).
    n += c
        .execute(
            "DELETE FROM devices WHERE last_seen_day < (to_timestamp($1::bigint) AT TIME ZONE 'UTC')::date - 180",
            &[&now],
        )
        .await?;
    // Anti-theft: results (locations) after 24 h, commands after 7 days.
    n += c
        .execute(
            "UPDATE device_commands SET result = NULL WHERE result IS NOT NULL AND updated_at < $1",
            &[&(now - 86_400)],
        )
        .await?;
    n += c
        .execute(
            "DELETE FROM device_commands WHERE created_at < $1",
            &[&(now - 7 * 86_400)],
        )
        .await?;
    n += c
        .execute(
            "DELETE FROM audit_log WHERE ts < $1",
            &[&(now - 365 * 86_400)],
        )
        .await?;
    Ok(n)
}
