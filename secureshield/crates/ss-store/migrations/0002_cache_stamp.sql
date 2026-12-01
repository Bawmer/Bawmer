-- Security fix (audit 2026-12-01): the verdict cache was keyed on mtime, which any
-- user can reset (`touch -r`), so a file could be swapped for malware with the same
-- size and timestamp and still be answered "clean" from cache. The key is now an
-- opaque change stamp built by the agent from fields an unprivileged user cannot
-- forge (Unix: ctime + device + inode). Old entries are dropped.
DROP TABLE verdict_cache;
CREATE TABLE verdict_cache (
  path        TEXT PRIMARY KEY,
  size        INTEGER NOT NULL,
  stamp       TEXT NOT NULL,
  sig_version INTEGER NOT NULL,
  sha256      TEXT NOT NULL,
  level       TEXT NOT NULL
);
