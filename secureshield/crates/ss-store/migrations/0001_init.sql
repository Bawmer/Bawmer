-- SecureShield local schema v1. Retention/egress per table: docs/data-model.md
CREATE TABLE setting (
  key        TEXT PRIMARY KEY,
  value_json TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE exclusion (
  id         INTEGER PRIMARY KEY,
  kind       TEXT NOT NULL CHECK (kind IN ('path', 'hash', 'process', 'publisher')),
  value      TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  created_by TEXT NOT NULL,
  UNIQUE (kind, value)
);

CREATE TABLE scan_task (
  id             INTEGER PRIMARY KEY,
  kind           TEXT NOT NULL CHECK (kind IN ('quick', 'full', 'custom', 'scheduled', 'realtime')),
  targets        TEXT NOT NULL,              -- JSON array of paths
  started_at     INTEGER NOT NULL,
  finished_at    INTEGER,
  files_scanned  INTEGER NOT NULL DEFAULT 0,
  bytes_scanned  INTEGER NOT NULL DEFAULT 0,
  files_skipped  INTEGER NOT NULL DEFAULT 0,
  threats_found  INTEGER NOT NULL DEFAULT 0,
  sig_version    INTEGER,
  status         TEXT NOT NULL CHECK (status IN ('running', 'completed', 'cancelled', 'failed'))
);

CREATE TABLE threat_event (
  id             INTEGER PRIMARY KEY,
  scan_id        INTEGER REFERENCES scan_task(id) ON DELETE SET NULL,
  ts             INTEGER NOT NULL,
  path           TEXT NOT NULL,
  inner_path     TEXT,
  sha256         TEXT NOT NULL,
  detection_name TEXT NOT NULL,
  layer          TEXT NOT NULL,
  level          TEXT NOT NULL,
  confidence     INTEGER NOT NULL,
  action         TEXT NOT NULL CHECK (action IN ('quarantined', 'reported', 'allowed', 'ignored', 'failed')),
  process_path   TEXT
);
CREATE INDEX threat_event_ts ON threat_event(ts);

CREATE TABLE quarantine_item (
  id             TEXT PRIMARY KEY,           -- random 128-bit hex
  original_path  TEXT NOT NULL,
  sha256         TEXT NOT NULL,
  size           INTEGER NOT NULL,
  detection_name TEXT NOT NULL,
  layer          TEXT NOT NULL,
  level          TEXT NOT NULL,
  quarantined_at INTEGER NOT NULL,
  key_id         TEXT NOT NULL,
  state          TEXT NOT NULL CHECK (state IN ('quarantined', 'restored', 'deleted')),
  state_changed_at INTEGER NOT NULL
);

CREATE TABLE signature_version (
  version      INTEGER PRIMARY KEY,
  published_at INTEGER NOT NULL,
  sha256       TEXT NOT NULL,
  applied_at   INTEGER NOT NULL,
  action       TEXT NOT NULL CHECK (action IN ('install', 'rollback'))
);

CREATE TABLE verdict_cache (
  path        TEXT PRIMARY KEY,
  size        INTEGER NOT NULL,
  mtime_ns    INTEGER NOT NULL,
  sig_version INTEGER NOT NULL,
  sha256      TEXT NOT NULL,
  level       TEXT NOT NULL
);

CREATE TABLE audit_log (
  id     INTEGER PRIMARY KEY,
  ts     INTEGER NOT NULL,
  actor  TEXT NOT NULL,
  action TEXT NOT NULL,
  target TEXT NOT NULL
);
