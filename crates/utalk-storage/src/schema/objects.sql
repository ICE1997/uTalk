-- Indexes, views and triggers. Dropped and recreated whenever this file (or
-- the schema version) changes, so edits here always reach existing databases.
-- Plain CREATE statements only: tables belong to migrations.

CREATE INDEX message_order ON messages(thread, id);
CREATE INDEX message_date ON messages(thread, sent_at);
CREATE INDEX incoming_order ON messages(thread, id) WHERE status IS NULL;
CREATE INDEX awaiting_ack ON messages(id) WHERE status = 'pending';
CREATE INDEX message_packets ON messages(thread,packet,id);
CREATE INDEX reply_targets ON replies(target);
CREATE INDEX classic_documents ON message_context(device) WHERE device IS NOT NULL;
-- The desktop resolves real member IDs when reading this small set. Do not
-- index the text of a message or bind a restored database to an old identity.
CREATE INDEX mentioned_posts ON message_context(id)
    WHERE recalled=0 AND json_valid(details) AND json_array_length(details,'$.mentions')>0;
CREATE INDEX nwt_device_id ON nwt_contacts(json_extract(peer_json,'$.nwt_uid'));
CREATE INDEX queued_for ON outbox(thread,identity,state,id);
CREATE INDEX outbox_deadlines ON outbox(expires) WHERE expires IS NOT NULL;
CREATE INDEX outbox_reply ON outbox_content(reply) WHERE reply IS NOT NULL;
CREATE INDEX forward_sources ON outbox_forwards(source);
CREATE INDEX group_pending ON group_jobs(state,member);
CREATE INDEX room_text_online ON room_text_jobs(member,auto_until) WHERE claim IS NULL;
CREATE INDEX pending_reminders ON message_marks(due) WHERE due IS NOT NULL AND notified=0;
CREATE INDEX pending_actions ON message_actions(due) WHERE due IS NOT NULL AND notified=0;

-- Native direct documents use nwt:<32-char peer>:<32-char document>
-- and optional per-segment suffixes. Other messages retain their integer ID.
CREATE VIEW incoming_units AS
SELECT m.id, m.thread, CASE WHEN x.device LIKE 'nwt:%' AND x.details IS NULL
   THEN substr(x.device,1,69) ELSE m.id END AS unit
FROM messages m LEFT JOIN message_context x ON x.id=m.id
WHERE m.status IS NULL;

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

-- 过期历史与有效队列分开计数。所有过期路径共用相同的上限，保留最近到期的 32 项。
CREATE TRIGGER trim_expired_outbox AFTER UPDATE OF state ON outbox
WHEN NEW.state='expired' AND OLD.state!='expired' BEGIN
    DELETE FROM outbox WHERE id IN (
        SELECT id FROM outbox WHERE thread=NEW.thread AND state='expired'
        ORDER BY expires DESC,id DESC LIMIT -1 OFFSET 32
    );
END;
CREATE TRIGGER discard_terminal_content AFTER UPDATE OF state ON outbox
WHEN NEW.state IN ('expired','unknown','changed') BEGIN
    DELETE FROM outbox_inline WHERE id=NEW.id;
END;
CREATE TRIGGER invalidate_deleted_reply AFTER DELETE ON messages BEGIN
    UPDATE outbox SET state='changed' WHERE id IN (SELECT id FROM outbox_content WHERE reply=OLD.id)
        AND state IN ('waiting','manual','failed');
END;
CREATE TRIGGER invalidate_recalled_reply AFTER UPDATE OF recalled ON message_context
WHEN NEW.recalled=1 BEGIN
    UPDATE outbox SET state='changed' WHERE id IN (SELECT id FROM outbox_content WHERE reply=NEW.id)
        AND state IN ('waiting','manual','failed');
END;
-- 正在提交的任务由发送方决定结果。只有放回队列时才检查认领期间发生的撤回。
CREATE TRIGGER invalidate_released_reply AFTER UPDATE OF state ON outbox
WHEN OLD.state='sending' AND NEW.state IN ('waiting','failed') BEGIN
    UPDATE outbox SET state='changed' WHERE id=NEW.id AND EXISTS (
        SELECT 1 FROM outbox_content c WHERE c.id=NEW.id AND c.reply IS NOT NULL AND NOT EXISTS (
            SELECT 1 FROM message_details WHERE thread=NEW.thread AND id=c.reply AND recalled=0));
END;
CREATE TRIGGER invalidate_deleted_forward AFTER DELETE ON messages BEGIN
    UPDATE outbox SET state='changed' WHERE id IN (SELECT id FROM outbox_forwards WHERE source=OLD.id)
        AND state IN ('waiting','manual','failed');
END;
CREATE TRIGGER invalidate_recalled_forward AFTER UPDATE OF recalled ON message_context
WHEN NEW.recalled=1 BEGIN
    UPDATE outbox SET state='changed' WHERE id IN (SELECT id FROM outbox_forwards WHERE source=NEW.id)
        AND state IN ('waiting','manual','failed');
END;
CREATE TRIGGER invalidate_released_forward AFTER UPDATE OF state ON outbox
WHEN OLD.state='sending' AND NEW.state IN ('waiting','failed') BEGIN
    UPDATE outbox SET state='changed' WHERE id=NEW.id AND EXISTS (
        SELECT 1 FROM outbox_forwards f WHERE f.id=NEW.id AND NOT EXISTS (
            SELECT 1 FROM message_details WHERE id=f.source AND recalled=0));
END;
CREATE TRIGGER remove_recalled_text_jobs AFTER UPDATE OF recalled ON message_context
WHEN NEW.recalled=1 BEGIN
    DELETE FROM room_text_jobs WHERE message_id=NEW.id;
END;
CREATE TRIGGER unmark_recalled AFTER UPDATE OF recalled ON message_context
WHEN NEW.recalled=1 BEGIN
    DELETE FROM message_marks WHERE id=NEW.id;
END;
CREATE TRIGGER remove_recalled_actions AFTER UPDATE OF recalled ON message_context
WHEN NEW.recalled=1 BEGIN
    DELETE FROM message_actions WHERE id=NEW.id;
END;
