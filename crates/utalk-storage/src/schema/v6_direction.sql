-- Version 6: an explicit direction. status used to double as the direction
-- (NULL = received) and stored 'delivered' for messages only sent.
CREATE TABLE messages_v6 (
    id INTEGER PRIMARY KEY,
    thread TEXT NOT NULL REFERENCES conversations(thread),
    packet TEXT NOT NULL,
    body TEXT NOT NULL,
    sent_at INTEGER NOT NULL,
    -- Delivery state of an outgoing message, NULL for a received one.
    status TEXT CHECK (status IN ('pending','sent','delivered','timeout')),
    outgoing INTEGER NOT NULL DEFAULT 0 CHECK (outgoing IN (0,1)),
    CHECK ((outgoing=1)=(status IS NOT NULL))
);
INSERT INTO messages_v6(id,thread,packet,body,sent_at,status,outgoing)
SELECT id,thread,packet,body,sent_at,status,status IS NOT NULL FROM messages;
DROP TABLE messages;
ALTER TABLE messages_v6 RENAME TO messages;
