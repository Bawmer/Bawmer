-- SecureShield account backend, schema 1 (ADR-0016). Times are Unix seconds.

CREATE TABLE users (
    id                BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    email             TEXT NOT NULL UNIQUE,           -- normalised (trimmed, lower case)
    auth_hash         TEXT NOT NULL,                  -- Argon2id PHC string of the client's auth key
    totp_secret       TEXT,                           -- base32, set once confirmed
    totp_pending      TEXT,                           -- base32, during enrolment
    totp_last_step    BIGINT NOT NULL DEFAULT 0,      -- replay protection
    locale            TEXT NOT NULL DEFAULT 'en',
    created_at        BIGINT NOT NULL,
    trial_started_at  BIGINT
);

CREATE TABLE devices (
    id             BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id        BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name           TEXT NOT NULL,
    platform       TEXT NOT NULL,
    created_at     BIGINT NOT NULL,
    last_seen_day  DATE NOT NULL                      -- a date, never a timestamp
);
CREATE INDEX devices_user ON devices(user_id);

CREATE TABLE sessions (
    token_hash  BYTEA PRIMARY KEY,                    -- SHA-256 of the bearer token
    user_id     BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    device_id   BIGINT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
    created_at  BIGINT NOT NULL,
    expires_at  BIGINT NOT NULL
);
CREATE INDEX sessions_user ON sessions(user_id);

CREATE TABLE subscriptions (
    id                     BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id                BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    provider               TEXT NOT NULL,             -- paddle | stripe | mock
    provider_subscription  TEXT NOT NULL,
    provider_customer      TEXT,
    status                 TEXT NOT NULL,             -- active | trialing | past_due | canceled | incomplete
    paid_until             BIGINT NOT NULL DEFAULT 0,
    cancel_at_period_end   BOOLEAN NOT NULL DEFAULT FALSE,
    updated_at             BIGINT NOT NULL,
    UNIQUE (provider, provider_subscription)
);
CREATE INDEX subscriptions_user ON subscriptions(user_id);

CREATE TABLE webhook_events (
    provider     TEXT NOT NULL,
    event_id     TEXT NOT NULL,
    received_at  BIGINT NOT NULL,
    PRIMARY KEY (provider, event_id)
);

CREATE TABLE reputation_hashes (
    sha256      BYTEA PRIMARY KEY,
    level       SMALLINT NOT NULL,                    -- 0 clean, 1 suspicious, 2 malicious
    name        TEXT NOT NULL,
    source      TEXT NOT NULL,
    updated_at  BIGINT NOT NULL
);

CREATE TABLE breach_records (
    id    TEXT PRIMARY KEY,
    data  JSONB NOT NULL                              -- catalogue entry as the client shows it
);
CREATE TABLE breach_keys (
    key        BYTEA NOT NULL,                        -- sha256("ss-breach-v1|" + address); range-scanned by prefix
    breach_id  TEXT NOT NULL REFERENCES breach_records(id) ON DELETE CASCADE,
    PRIMARY KEY (key, breach_id)
);

CREATE TABLE telemetry_queue (
    id           BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    received_at  BIGINT NOT NULL,
    payload      JSONB NOT NULL
);
CREATE TABLE telemetry_events (
    day         DATE NOT NULL,
    install_id  TEXT NOT NULL,                        -- random, rotated monthly by the client
    event       TEXT NOT NULL,
    props       JSONB NOT NULL
);
CREATE INDEX telemetry_events_day ON telemetry_events(day);

CREATE TABLE sync_docs (
    user_id     BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind        TEXT NOT NULL,
    version     BIGINT NOT NULL,
    ciphertext  BYTEA NOT NULL,                       -- encrypted on the device; the server cannot read it
    updated_at  BIGINT NOT NULL,
    PRIMARY KEY (user_id, kind)
);

CREATE TABLE audit_log (
    id       BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    ts       BIGINT NOT NULL,
    user_id  BIGINT,                                  -- kept after account deletion as NULL
    action   TEXT NOT NULL,
    detail   TEXT NOT NULL DEFAULT ''
);
CREATE INDEX audit_log_ts ON audit_log(ts);
