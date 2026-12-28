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
CREATE INDEX IF NOT EXISTS message_date ON messages(thread, sent_at);
CREATE INDEX IF NOT EXISTS incoming_order ON messages(thread, id) WHERE status IS NULL;
CREATE INDEX IF NOT EXISTS awaiting_ack ON messages(id) WHERE status = 'pending';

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
CREATE INDEX IF NOT EXISTS reply_targets ON replies(target);
CREATE INDEX IF NOT EXISTS message_packets ON messages(thread,packet,id);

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
CREATE INDEX IF NOT EXISTS classic_documents ON message_context(device) WHERE device IS NOT NULL;
-- The desktop resolves real member IDs when reading this small set. Do not
-- index the text of a message or bind a restored database to an old identity.
CREATE INDEX IF NOT EXISTS mentioned_posts ON message_context(id)
    WHERE recalled=0 AND json_valid(details) AND json_array_length(details,'$.mentions')>0;
-- Native direct documents use nwt:<32-char peer>:<32-char document>
-- and optional per-segment suffixes. Other messages retain their integer ID.
CREATE VIEW IF NOT EXISTS incoming_units AS
SELECT m.id, m.thread, CASE WHEN x.device LIKE 'nwt:%' AND x.details IS NULL
   THEN substr(x.device,1,69) ELSE m.id END AS unit
FROM messages m LEFT JOIN message_context x ON x.id=m.id
WHERE m.status IS NULL;
DROP VIEW IF EXISTS message_details;
CREATE VIEW message_details AS
SELECT m.id,m.thread,m.packet,
    CASE WHEN p.id IS NULL THEN m.body ELSE substr(m.body,1,p.visible_chars) END AS body,
    CASE WHEN p.id IS NOT NULL THEN m.body END AS original_text,
    m.sent_at,m.status,a.data,b.id IS NOT NULL AS starred,r.target,r.mine,r.excerpt,
    x.device,x.details,coalesce(x.recalled,0) AS recalled
FROM messages m LEFT JOIN attachments a ON a.message_id=m.id
LEFT JOIN bookmarks b ON b.id=m.id LEFT JOIN replies r ON r.id=m.id
LEFT JOIN message_context x ON x.id=m.id
LEFT JOIN nwt_promotion p ON p.id=m.id;

CREATE TABLE IF NOT EXISTS nwt_contacts (
    addr TEXT PRIMARY KEY NOT NULL,
    peer_json TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS nwt_device_id ON nwt_contacts(json_extract(peer_json,'$.nwt_uid'));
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
CREATE INDEX IF NOT EXISTS queued_for ON outbox(thread,identity,state,id);

-- 过期历史与有效队列分开计数。所有过期路径共用相同的上限，保留最近到期的 32 项。
CREATE TRIGGER IF NOT EXISTS trim_expired_outbox AFTER UPDATE OF state ON outbox
WHEN NEW.state='expired' AND OLD.state!='expired' BEGIN
    DELETE FROM outbox WHERE id IN (
        SELECT id FROM outbox WHERE thread=NEW.thread AND state='expired'
        ORDER BY expires DESC,id DESC LIMIT -1 OFFSET 32
    );
END;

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
CREATE INDEX IF NOT EXISTS outbox_reply ON outbox_content(reply) WHERE reply IS NOT NULL;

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
CREATE TRIGGER IF NOT EXISTS discard_terminal_content AFTER UPDATE OF state ON outbox
WHEN NEW.state IN ('expired','unknown','changed') BEGIN
    DELETE FROM outbox_inline WHERE id=NEW.id;
END;
CREATE TRIGGER IF NOT EXISTS invalidate_deleted_reply AFTER DELETE ON messages BEGIN
    UPDATE outbox SET state='changed' WHERE id IN (SELECT id FROM outbox_content WHERE reply=OLD.id)
        AND state IN ('waiting','manual','failed');
END;
CREATE TRIGGER IF NOT EXISTS invalidate_recalled_reply AFTER UPDATE OF recalled ON message_context
WHEN NEW.recalled=1 BEGIN
    UPDATE outbox SET state='changed' WHERE id IN (SELECT id FROM outbox_content WHERE reply=NEW.id)
        AND state IN ('waiting','manual','failed');
END;
-- 正在提交的任务由发送方决定结果。只有放回队列时才检查认领期间发生的撤回。
CREATE TRIGGER IF NOT EXISTS invalidate_released_reply AFTER UPDATE OF state ON outbox
WHEN OLD.state='sending' AND NEW.state IN ('waiting','failed') BEGIN
    UPDATE outbox SET state='changed' WHERE id=NEW.id AND EXISTS (
        SELECT 1 FROM outbox_content c WHERE c.id=NEW.id AND c.reply IS NOT NULL AND NOT EXISTS (
            SELECT 1 FROM message_details WHERE thread=NEW.thread AND id=c.reply AND recalled=0));
END;

-- Forwarding is a snapshot, but each unsent row still depends on the original
-- local messages. Do not cascade when the original disappears during a claim.
CREATE TABLE IF NOT EXISTS outbox_forwards (
    id INTEGER NOT NULL REFERENCES outbox(id) ON DELETE CASCADE,
    source INTEGER NOT NULL,
    PRIMARY KEY(id,source)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS forward_sources ON outbox_forwards(source);
CREATE TRIGGER IF NOT EXISTS invalidate_deleted_forward AFTER DELETE ON messages BEGIN
    UPDATE outbox SET state='changed' WHERE id IN (SELECT id FROM outbox_forwards WHERE source=OLD.id)
        AND state IN ('waiting','manual','failed');
END;
CREATE TRIGGER IF NOT EXISTS invalidate_recalled_forward AFTER UPDATE OF recalled ON message_context
WHEN NEW.recalled=1 BEGIN
    UPDATE outbox SET state='changed' WHERE id IN (SELECT id FROM outbox_forwards WHERE source=NEW.id)
        AND state IN ('waiting','manual','failed');
END;
CREATE TRIGGER IF NOT EXISTS invalidate_released_forward AFTER UPDATE OF state ON outbox
WHEN OLD.state='sending' AND NEW.state IN ('waiting','failed') BEGIN
    UPDATE outbox SET state='changed' WHERE id=NEW.id AND EXISTS (
        SELECT 1 FROM outbox_forwards f WHERE f.id=NEW.id AND NOT EXISTS (
            SELECT 1 FROM message_details WHERE id=f.source AND recalled=0));
END;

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
CREATE INDEX IF NOT EXISTS group_pending ON group_jobs(state,member);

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
CREATE INDEX IF NOT EXISTS room_text_online ON room_text_jobs(member,auto_until) WHERE claim IS NULL;
CREATE TRIGGER IF NOT EXISTS remove_recalled_text_jobs AFTER UPDATE OF recalled ON message_context
WHEN NEW.recalled=1 BEGIN
    DELETE FROM room_text_jobs WHERE message_id=NEW.id;
END;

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
CREATE INDEX IF NOT EXISTS pending_reminders ON message_marks(due)
    WHERE due IS NOT NULL AND notified=0;
CREATE TRIGGER IF NOT EXISTS unmark_recalled AFTER UPDATE OF recalled ON message_context
WHEN NEW.recalled=1 BEGIN
    DELETE FROM message_marks WHERE id=NEW.id;
END;
CREATE TABLE IF NOT EXISTS message_actions (
    id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    title TEXT NOT NULL, due INTEGER, notified INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS pending_actions ON message_actions(due)
    WHERE due IS NOT NULL AND notified=0;
CREATE TRIGGER IF NOT EXISTS remove_recalled_actions AFTER UPDATE OF recalled ON message_context
WHEN NEW.recalled=1 BEGIN
    DELETE FROM message_actions WHERE id=NEW.id;
END;
