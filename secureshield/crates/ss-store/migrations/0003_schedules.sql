-- Phase 2: scheduled scans. Times are wall-clock in the machine's local time zone.
CREATE TABLE schedule (
  id         INTEGER PRIMARY KEY,
  kind       TEXT NOT NULL CHECK (kind IN ('quick', 'full')),
  cadence    TEXT NOT NULL CHECK (cadence IN ('daily', 'weekly')),
  weekday    INTEGER CHECK (weekday BETWEEN 0 AND 6),   -- 0 = Monday; weekly only
  hour       INTEGER NOT NULL CHECK (hour BETWEEN 0 AND 23),
  minute     INTEGER NOT NULL CHECK (minute BETWEEN 0 AND 59),
  enabled    INTEGER NOT NULL DEFAULT 1,
  created_at INTEGER NOT NULL,
  last_run   INTEGER
);
