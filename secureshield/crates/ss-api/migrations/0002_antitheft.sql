-- Schema 2 (ADR-0017): web-console sessions and anti-theft commands.

-- Console sessions belong to no device (they must not use a device slot).
ALTER TABLE sessions ALTER COLUMN device_id DROP NOT NULL;
ALTER TABLE sessions ADD COLUMN console BOOLEAN NOT NULL DEFAULT FALSE;

-- Remote lock / locate / siren / wipe. The command is authenticated end to
-- end with a key derived from the password (the server cannot forge one);
-- the result (a location) is encrypted with the sync key (the server cannot
-- read it).
CREATE TABLE device_commands (
    id          BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id     BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    device_id   BIGINT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
    kind        TEXT NOT NULL,                        -- lock | locate | siren | wipe
    payload     JSONB NOT NULL,                       -- nonce, issued_at, message, mac
    status      TEXT NOT NULL DEFAULT 'pending',      -- pending | delivered | done | rejected | failed
    result      BYTEA,                                -- sealed with the sync key; cleared after 24 h
    created_at  BIGINT NOT NULL,
    updated_at  BIGINT NOT NULL
);
CREATE INDEX device_commands_device ON device_commands(device_id, status);
