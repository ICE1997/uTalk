-- Version 5: every stored time is in milliseconds since the Unix epoch.
-- outbox.expires and group_sources.auto_until held seconds.
CREATE TABLE outbox_v5 (
 id INTEGER PRIMARY KEY AUTOINCREMENT,
 thread TEXT NOT NULL,
 identity TEXT NOT NULL,
 expires_ms INTEGER,
 body TEXT NOT NULL,
 state TEXT NOT NULL DEFAULT 'waiting'
);
INSERT INTO outbox_v5(id,thread,identity,expires_ms,body,state)
SELECT id,thread,identity,
    CASE WHEN expires>9223372036854775 THEN 9223372036854775807 ELSE expires*1000 END,
    body,state
FROM outbox;
-- Keep the AUTOINCREMENT high-water mark; RENAME carries it over.
DELETE FROM sqlite_sequence WHERE name='outbox_v5';
INSERT INTO sqlite_sequence(name,seq) SELECT 'outbox_v5',seq FROM sqlite_sequence WHERE name='outbox';
DROP TABLE outbox;
ALTER TABLE outbox_v5 RENAME TO outbox;

CREATE TABLE group_sources_v5 (
    message_id INTEGER PRIMARY KEY REFERENCES attachments(message_id) ON DELETE CASCADE,
    source TEXT NOT NULL,
    auto_until_ms INTEGER NOT NULL
);
INSERT INTO group_sources_v5(message_id,source,auto_until_ms)
SELECT message_id,source,
    CASE WHEN auto_until>9223372036854775 THEN 9223372036854775807 ELSE auto_until*1000 END
FROM group_sources;
DROP TABLE group_sources;
ALTER TABLE group_sources_v5 RENAME TO group_sources;
