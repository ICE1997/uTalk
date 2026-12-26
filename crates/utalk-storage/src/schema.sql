CREATE TABLE IF NOT EXISTS conversations (
    thread TEXT PRIMARY KEY NOT NULL,
    peer_json TEXT NOT NULL,
    read_through INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS messages (
    id INTEGER PRIMARY KEY,
    thread TEXT NOT NULL REFERENCES conversations(thread),
    packet TEXT NOT NULL,
    body TEXT NOT NULL,
    sent_at INTEGER NOT NULL,
    status TEXT CHECK (status IN ('pending', 'delivered', 'timeout'))
);

CREATE INDEX IF NOT EXISTS message_order ON messages(thread, id);
CREATE INDEX IF NOT EXISTS incoming_order ON messages(thread, id) WHERE status IS NULL;
CREATE INDEX IF NOT EXISTS awaiting_ack ON messages(id) WHERE status = 'pending';

CREATE TABLE IF NOT EXISTS attachments (
    message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    uid TEXT UNIQUE NOT NULL,
    data TEXT NOT NULL
);
