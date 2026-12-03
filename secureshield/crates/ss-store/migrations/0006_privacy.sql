-- Blocked tracker requests per day and tracker network, reported by the
-- browser extension (privacy report). Counts only: no pages, no URLs.
CREATE TABLE tracker_daily (
    day    TEXT NOT NULL,             -- YYYY-MM-DD (UTC)
    owner  TEXT NOT NULL,             -- tracker network / company
    count  INTEGER NOT NULL,
    PRIMARY KEY (day, owner)
);
