-- Schema version 1: the tables of uTalk 1.7.x/1.8.0, frozen. NEVER edit this
-- file: it is the starting point every database (fresh or upgraded) passes
-- through. Change tables with a new migration and indexes, views and
-- triggers in objects.sql.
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

CREATE TABLE IF NOT EXISTS attachments (
    message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    uid TEXT UNIQUE NOT NULL,
    data TEXT NOT NULL
);

-- A saved contact does not require a message or a currently reachable peer.
CREATE TABLE IF NOT EXISTS contact_profiles (
    thread TEXT PRIMARY KEY NOT NULL,
    data TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS transfer_limits (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    data TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS network_preferences (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    data TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS downloads (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    directory TEXT NOT NULL
);

-- Keep ids monotonic even after deleting the last message in an old database.
CREATE TABLE IF NOT EXISTS message_sequence (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1), value INTEGER NOT NULL
);
INSERT OR IGNORE INTO message_sequence SELECT 1, coalesce(max(id),0) FROM messages;
UPDATE message_sequence SET value=max(value,coalesce((SELECT max(id) FROM messages),0));

CREATE TABLE IF NOT EXISTS thread_flags (
    thread TEXT PRIMARY KEY NOT NULL,
    muted INTEGER NOT NULL DEFAULT 0,
    hidden INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS bookmarks (
    id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS replies (
    id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    target INTEGER REFERENCES messages(id) ON DELETE SET NULL,
    mine INTEGER NOT NULL,
    excerpt TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS installation (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1), device TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS rooms (
    id TEXT PRIMARY KEY NOT NULL, data TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS message_context (
    id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    device TEXT, details TEXT, recalled INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS received_posts (
    thread TEXT NOT NULL, author TEXT NOT NULL, post TEXT NOT NULL,
    PRIMARY KEY(thread,author,post)
);
-- Derived only for known inbound NWT promotion suffixes. Backups retain the raw body.
CREATE TABLE IF NOT EXISTS nwt_promotion (
    id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    visible_chars INTEGER NOT NULL CHECK(visible_chars>0)
);

CREATE TABLE IF NOT EXISTS nwt_contacts (
    addr TEXT PRIMARY KEY NOT NULL,
    peer_json TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS image_rules (
    thread TEXT PRIMARY KEY, scope TEXT NOT NULL, mib INTEGER NOT NULL CHECK(mib BETWEEN 1 AND 16)
);
CREATE TABLE IF NOT EXISTS own_card (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1), status INTEGER NOT NULL,
    signature TEXT NOT NULL, png BLOB
);
-- Outgoing intent is not chat history. A claimed row is never auto-sent twice.
CREATE TABLE IF NOT EXISTS outbox (
 id INTEGER PRIMARY KEY AUTOINCREMENT,
 thread TEXT NOT NULL,
 identity TEXT NOT NULL,
 expires INTEGER,
 body TEXT NOT NULL,
 state TEXT NOT NULL DEFAULT 'waiting'
);

-- The MCP client and its live send authorization never enter a backup.
CREATE TABLE IF NOT EXISTS outbox_mcp (
    id INTEGER PRIMARY KEY REFERENCES outbox(id) ON DELETE CASCADE,
    send_id TEXT UNIQUE NOT NULL
);

-- Local-only capabilities. Neither snapshots nor queued text belong in archives.
CREATE TABLE IF NOT EXISTS outbox_files (
    id INTEGER PRIMARY KEY REFERENCES outbox(id) ON DELETE CASCADE,
    snapshot TEXT NOT NULL,
    transfer_uid TEXT UNIQUE,
    attempts INTEGER NOT NULL DEFAULT 0,
    recover INTEGER NOT NULL
);

-- 待发引用指向原会话的消息，不复制被引正文。删除或撤回原消息时保留任务，
-- 标为不可发送，不能把引用静默降级成普通文字。列表只读这张小表。
CREATE TABLE IF NOT EXISTS outbox_content (
    id INTEGER PRIMARY KEY REFERENCES outbox(id) ON DELETE CASCADE,
    reply INTEGER,
    images INTEGER NOT NULL CHECK(images BETWEEN 0 AND 16),
    CHECK(reply IS NOT NULL OR images>0)
);

-- 只在认领时按序取回原段落。粘贴图保留二进制，磁盘图片只保存校验快照。
CREATE TABLE IF NOT EXISTS outbox_inline (
    id INTEGER NOT NULL REFERENCES outbox_content(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    body TEXT,
    png BLOB,
    snapshot TEXT,
    PRIMARY KEY(id,position),
    CHECK((body IS NOT NULL)+(png IS NOT NULL)+(snapshot IS NOT NULL)=1)
) WITHOUT ROWID;

-- Forwarding is a snapshot, but each unsent row still depends on the original
-- local messages. Do not cascade when the original disappears during a claim.
CREATE TABLE IF NOT EXISTS outbox_forwards (
    id INTEGER NOT NULL REFERENCES outbox(id) ON DELETE CASCADE,
    source INTEGER NOT NULL,
    PRIMARY KEY(id,source)
) WITHOUT ROWID;

-- Local-only send authorizations. Never exported or restored from archives.
CREATE TABLE IF NOT EXISTS group_sources (
    message_id INTEGER PRIMARY KEY REFERENCES attachments(message_id) ON DELETE CASCADE,
    source TEXT NOT NULL,
    auto_until INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS group_jobs (
    uid TEXT PRIMARY KEY NOT NULL,
    message_id INTEGER NOT NULL REFERENCES group_sources(message_id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    member TEXT NOT NULL,
    addr TEXT,
    state TEXT NOT NULL,
    generation INTEGER NOT NULL DEFAULT 0,
    individual INTEGER NOT NULL,
    UNIQUE(message_id,member)
);

-- Local room text grants are not part of chat backups. The message stores
-- the body and per-member receipt; these rows never duplicate either.
CREATE TABLE IF NOT EXISTS room_text_jobs (
    message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    member TEXT NOT NULL,
    owner TEXT NOT NULL,
    identity TEXT,
    auto_until INTEGER NOT NULL DEFAULT 0,
    generation INTEGER NOT NULL DEFAULT 0,
    claim TEXT UNIQUE,
    PRIMARY KEY(message_id,member)
);

CREATE TABLE IF NOT EXISTS quick_replies (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    category TEXT NOT NULL, body TEXT NOT NULL
);
-- Seed once, including when the user later deletes every phrase.
INSERT INTO quick_replies(category, body)
SELECT '日常', value FROM json_each('["收到，谢谢！","我先确认一下，稍后回复。","方便时请发我一份，谢谢。"]')
WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name='quick_replies');

CREATE TABLE IF NOT EXISTS message_marks (
    id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    pinned INTEGER NOT NULL DEFAULT 0, due INTEGER, notified INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS message_actions (
    id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    title TEXT NOT NULL, due INTEGER, notified INTEGER NOT NULL DEFAULT 0
);

-- Bookkeeping for objects.sql (views, triggers and indexes).
CREATE TABLE IF NOT EXISTS schema_meta (
    key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL
);
