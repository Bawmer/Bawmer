-- Phase 4. 1) threat_event gains action 'blocked' (process terminated by the
-- behaviour shield). SQLite cannot alter a CHECK constraint, so the table is
-- rebuilt with its rows copied.
CREATE TABLE threat_event_new (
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
  action         TEXT NOT NULL CHECK (action IN ('quarantined', 'reported', 'allowed', 'ignored', 'failed', 'blocked')),
  process_path   TEXT
);
INSERT INTO threat_event_new SELECT * FROM threat_event;
DROP TABLE threat_event;
ALTER TABLE threat_event_new RENAME TO threat_event;
CREATE INDEX threat_event_ts ON threat_event(ts);

-- 2) Ransomware shield: last known-good versions of protected files
-- (content-addressed blobs under <data_dir>/shield/objects) and incidents.
CREATE TABLE shield_version (
  id          INTEGER PRIMARY KEY,
  path        TEXT NOT NULL,
  sha256      TEXT NOT NULL,
  size        INTEGER NOT NULL,
  captured_at INTEGER NOT NULL
);
CREATE INDEX shield_version_path ON shield_version(path, captured_at);
CREATE INDEX shield_version_sha ON shield_version(sha256);

CREATE TABLE shield_incident (
  id            INTEGER PRIMARY KEY,
  started_at    INTEGER NOT NULL,
  ended_at      INTEGER,
  reason        TEXT NOT NULL,
  status        TEXT NOT NULL CHECK (status IN ('active', 'rolled_back', 'resolved')),
  affected_json TEXT NOT NULL DEFAULT '[]',
  renamed_json  TEXT NOT NULL DEFAULT '[]',
  suspects_json TEXT NOT NULL DEFAULT '[]'
);
