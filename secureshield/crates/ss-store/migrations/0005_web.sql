-- Web / e-mail shield events (blocked or warned addresses, analysed mails).
-- Local only, kept 30 days (docs/data-model.md): no browsing history, only
-- addresses the shield acted on.
CREATE TABLE web_event (
    id        INTEGER PRIMARY KEY,
    ts        INTEGER NOT NULL,
    source    TEXT NOT NULL,          -- dns | browser | email | check
    host      TEXT NOT NULL,
    url       TEXT,
    category  TEXT,
    action    TEXT NOT NULL,          -- block | warn | allow
    reason    TEXT NOT NULL
);
CREATE INDEX web_event_ts ON web_event (ts);
