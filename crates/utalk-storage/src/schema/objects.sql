-- Indexes, views and triggers. Dropped and recreated whenever this file (or
-- the schema version) changes, so edits here always reach existing databases.
-- Plain CREATE statements only: tables belong to migrations.

CREATE INDEX message_order ON messages(thread, id);
CREATE INDEX message_date ON messages(thread, sent_at);
CREATE INDEX incoming_order ON messages(thread, id) WHERE outgoing=0;
CREATE INDEX awaiting_ack ON messages(id) WHERE status = 'pending';
CREATE INDEX message_packets ON messages(thread,packet,id);
CREATE INDEX reply_targets ON replies(target);
CREATE INDEX received_post_ages ON received_posts(seen_at);
CREATE INDEX relocation_order ON relocations(thread, at);
CREATE INDEX shake_order ON shakes(thread, at);
CREATE INDEX mcp_send_owner ON mcp_sends(owner, created_at);
CREATE INDEX classic_documents ON message_context(device) WHERE device IS NOT NULL;
-- The desktop resolves the local member ID (roster or installation) when
-- reading; a restored database is never bound to an old identity.
CREATE INDEX mentioned_members ON message_mentions(member, message_id);
CREATE INDEX nwt_device_id ON nwt_contacts(nwt_uid) WHERE nwt_uid IS NOT NULL;
CREATE INDEX conversation_nodes ON conversations(node) WHERE node IS NOT NULL;
CREATE INDEX queued_for ON outbox(thread,identity,state,id);
CREATE INDEX outbox_deadlines ON outbox(expires_ms) WHERE expires_ms IS NOT NULL;
CREATE INDEX outbox_reply ON outbox_content(reply) WHERE reply IS NOT NULL;
CREATE INDEX forward_sources ON outbox_forwards(source);
CREATE INDEX group_pending ON group_jobs(state,member);
-- Startup recovery, deletion guards and the transfer center look for live transfers.
CREATE INDEX active_attachments ON attachments(stage)
    WHERE stage IN ('queued','waiting','transferring');
CREATE INDEX room_text_online ON room_text_jobs(member,auto_until) WHERE claim IS NULL;
CREATE INDEX pending_reminders ON message_marks(due) WHERE due IS NOT NULL AND notified=0;
CREATE INDEX pending_actions ON message_actions(due) WHERE due IS NOT NULL AND notified=0;

-- Native direct documents use nwt:<32-char peer>:<32-char document>
-- and optional per-segment suffixes. Other messages retain their integer ID.
CREATE VIEW incoming_units AS
SELECT m.id, m.thread, CASE WHEN x.device LIKE 'nwt:%' AND x.details IS NULL
   THEN substr(x.device,1,69) ELSE m.id END AS unit
FROM messages m LEFT JOIN message_context x ON x.id=m.id
WHERE m.outgoing=0;

-- The serialized Transfer, reassembled from columns and `extra`. Writers
-- insert or update `data` here; the triggers below split it again.
CREATE VIEW attachment_json AS
SELECT a.*, json_set(a.extra,
    -- Only a group share has a durable flag; otherwise rewrite uid (a no-op).
    iif(a.durable IS NULL,'$.uid','$.group_share.durable'),
    iif(a.durable IS NULL,a.uid,json(iif(a.durable,'true','false'))),
    -- Likewise only an incoming 内网通 image has native_image.
    iif(a.native_image IS NULL,'$.uid','$.native_image'),
    iif(a.native_image IS NULL,a.uid,json(a.native_image)),
    '$.uid',a.uid,'$.stage',a.stage,
    '$.file.name',a.name,'$.file.size',a.size,'$.file.image',json(iif(a.image,'true','false')),
    '$.folder',json(iif(a.folder,'true','false')),
    '$.outgoing',json(iif(a.outgoing,'true','false')),
    '$.done',a.done,'$.retained',a.retained,
    '$.interrupted',json(iif(a.interrupted,'true','false')),
    '$.image_acknowledged',json(iif(a.acknowledged,'true','false')),
    '$.outbox_managed',json(iif(a.outbox_managed,'true','false')),
    '$.classic_document',a.classic_document) AS data
FROM attachments a;
CREATE TRIGGER attachment_json_insert INSTEAD OF INSERT ON attachment_json BEGIN
    INSERT INTO attachments(message_id,uid,stage,name,size,image,folder,outgoing,done,retained,
        interrupted,acknowledged,outbox_managed,classic_document,durable,native_image,extra)
    VALUES(NEW.message_id,NEW.uid,
        json_extract(NEW.data,'$.stage'),json_extract(NEW.data,'$.file.name'),
        json_extract(NEW.data,'$.file.size'),coalesce(json_extract(NEW.data,'$.file.image'),0),
        coalesce(json_extract(NEW.data,'$.folder'),0),coalesce(json_extract(NEW.data,'$.outgoing'),0),
        coalesce(json_extract(NEW.data,'$.done'),0),coalesce(json_extract(NEW.data,'$.retained'),0),
        coalesce(json_extract(NEW.data,'$.interrupted'),0),
        coalesce(json_extract(NEW.data,'$.image_acknowledged'),0),
        coalesce(json_extract(NEW.data,'$.outbox_managed'),0),
        json_extract(NEW.data,'$.classic_document'),
        CASE WHEN json_type(NEW.data,'$.group_share')='object'
             THEN coalesce(json_extract(NEW.data,'$.group_share.durable'),0) END,
        CASE WHEN json_type(NEW.data,'$.native_image')='object'
             THEN json_extract(NEW.data,'$.native_image') END,
        json_remove(NEW.data,'$.uid','$.stage','$.file.name','$.file.size','$.file.image',
            '$.folder','$.outgoing','$.done','$.retained','$.interrupted','$.image_acknowledged',
            '$.outbox_managed','$.classic_document','$.group_share.durable','$.native_image'));
END;
CREATE TRIGGER attachment_json_update INSTEAD OF UPDATE OF data ON attachment_json BEGIN
    UPDATE attachments SET
        stage=json_extract(NEW.data,'$.stage'),name=json_extract(NEW.data,'$.file.name'),
        size=json_extract(NEW.data,'$.file.size'),
        image=coalesce(json_extract(NEW.data,'$.file.image'),0),
        folder=coalesce(json_extract(NEW.data,'$.folder'),0),
        outgoing=coalesce(json_extract(NEW.data,'$.outgoing'),0),
        done=coalesce(json_extract(NEW.data,'$.done'),0),
        retained=coalesce(json_extract(NEW.data,'$.retained'),0),
        interrupted=coalesce(json_extract(NEW.data,'$.interrupted'),0),
        acknowledged=coalesce(json_extract(NEW.data,'$.image_acknowledged'),0),
        outbox_managed=coalesce(json_extract(NEW.data,'$.outbox_managed'),0),
        classic_document=json_extract(NEW.data,'$.classic_document'),
        durable=CASE WHEN json_type(NEW.data,'$.group_share')='object'
            THEN coalesce(json_extract(NEW.data,'$.group_share.durable'),0) END,
        native_image=CASE WHEN json_type(NEW.data,'$.native_image')='object'
            THEN json_extract(NEW.data,'$.native_image') END,
        extra=json_remove(NEW.data,'$.uid','$.stage','$.file.name','$.file.size','$.file.image',
            '$.folder','$.outgoing','$.done','$.retained','$.interrupted','$.image_acknowledged',
            '$.outbox_managed','$.classic_document','$.group_share.durable','$.native_image')
    WHERE message_id=OLD.message_id;
END;

-- A message row as archived: the direction is implied by the status.
CREATE VIEW message_rows AS
SELECT id,thread,packet,body,sent_at,status FROM messages;
CREATE TRIGGER message_rows_insert INSTEAD OF INSERT ON message_rows BEGIN
    INSERT INTO messages(id,thread,packet,body,sent_at,status,outgoing)
    VALUES(NEW.id,NEW.thread,NEW.packet,NEW.body,NEW.sent_at,NEW.status,NEW.status IS NOT NULL);
END;

-- The archived own_card row: JSON cannot hold the picture's BLOB.
CREATE VIEW own_card_rows AS
SELECT singleton,status,signature,iif(png IS NULL,NULL,hex(png)) AS png_hex FROM own_card;
CREATE TRIGGER own_card_rows_insert INSTEAD OF INSERT ON own_card_rows BEGIN
    INSERT INTO own_card(singleton,status,signature,png)
    VALUES(NEW.singleton,NEW.status,NEW.signature,unhex(NEW.png_hex));
END;

-- The serialized group post Details, reassembled from the residual JSON and
-- the receipt and mention rows. Writes go through the triggers below.
CREATE VIEW message_context_json AS
SELECT x.id, x.device, x.recalled,
    CASE WHEN x.details IS NOT NULL THEN json_set(x.details,
        '$.mentions', json((SELECT json_group_array(member) FROM (
            SELECT member FROM message_mentions WHERE message_id=x.id ORDER BY position))),
        '$.deliveries', json((SELECT json_group_array(json(d)) FROM (
            SELECT json_patch(json_object(
                'individual', json(iif(individual,'true','false')),
                'member', json_object('id',member,'nick',nick,'joined',json(iif(joined,'true','false'))),
                'status', status, 'uid', uid),
                -- A merge patch drops "summary" when there is none.
                json_object('summary', json(summary))) AS d
            FROM message_deliveries WHERE message_id=x.id ORDER BY position))))
    END AS details
FROM message_context x;
CREATE TRIGGER message_context_json_insert INSTEAD OF INSERT ON message_context_json BEGIN
    INSERT INTO message_context(id,device,details,recalled)
    VALUES(NEW.id,NEW.device,json_remove(NEW.details,'$.mentions','$.deliveries'),
        coalesce(NEW.recalled,0));
    INSERT INTO message_deliveries(message_id,position,member,nick,joined,status,uid,individual,summary)
    SELECT NEW.id, d.key, json_extract(d.value,'$.member.id'), json_extract(d.value,'$.member.nick'),
        coalesce(json_extract(d.value,'$.member.joined'),1), json_extract(d.value,'$.status'),
        json_extract(d.value,'$.uid'), coalesce(json_extract(d.value,'$.individual'),0),
        json_extract(d.value,'$.summary')
    FROM json_each(NEW.details,'$.deliveries') d
    WHERE json_type(NEW.details,'$.deliveries')='array';
    INSERT INTO message_mentions(message_id,position,member)
    SELECT NEW.id, j.key, j.value FROM json_each(NEW.details,'$.mentions') j
    WHERE json_type(NEW.details,'$.mentions')='array' AND j.type='text';
END;
CREATE TRIGGER message_context_json_update INSTEAD OF UPDATE OF details ON message_context_json BEGIN
    UPDATE message_context SET details=json_remove(NEW.details,'$.mentions','$.deliveries')
    WHERE id=OLD.id;
    DELETE FROM message_deliveries WHERE message_id=OLD.id;
    DELETE FROM message_mentions WHERE message_id=OLD.id;
    INSERT INTO message_deliveries(message_id,position,member,nick,joined,status,uid,individual,summary)
    SELECT OLD.id, d.key, json_extract(d.value,'$.member.id'), json_extract(d.value,'$.member.nick'),
        coalesce(json_extract(d.value,'$.member.joined'),1), json_extract(d.value,'$.status'),
        json_extract(d.value,'$.uid'), coalesce(json_extract(d.value,'$.individual'),0),
        json_extract(d.value,'$.summary')
    FROM json_each(NEW.details,'$.deliveries') d
    WHERE json_type(NEW.details,'$.deliveries')='array';
    INSERT INTO message_mentions(message_id,position,member)
    SELECT OLD.id, j.key, j.value FROM json_each(NEW.details,'$.mentions') j
    WHERE json_type(NEW.details,'$.mentions')='array' AND j.type='text';
END;

CREATE VIEW message_details AS
SELECT m.id,m.thread,m.packet,
    CASE WHEN p.id IS NULL THEN m.body ELSE substr(m.body,1,p.visible_chars) END AS body,
    CASE WHEN p.id IS NOT NULL THEN m.body END AS original_text,
    m.sent_at,m.status,m.outgoing,a.data,a.stage,a.classic_document,a.image,a.folder,
    b.id IS NOT NULL AS starred,r.target,r.mine,r.excerpt,
    x.device,x.details,coalesce(x.recalled,0) AS recalled
FROM messages m LEFT JOIN attachment_json a ON a.message_id=m.id
LEFT JOIN bookmarks b ON b.id=m.id LEFT JOIN replies r ON r.id=m.id
LEFT JOIN message_context_json x ON x.id=m.id
LEFT JOIN nwt_promotion p ON p.id=m.id;

-- The address book row as archived: the observation time inside the peer
-- JSON, as before version 4. Inserts split it again.
CREATE VIEW nwt_contact_json AS
SELECT rowid AS seq, addr, CASE WHEN last_seen IS NULL THEN peer_json
    ELSE json_set(peer_json,'$.last_seen',last_seen) END AS peer_json
FROM nwt_contacts;
CREATE TRIGGER nwt_contact_json_insert INSTEAD OF INSERT ON nwt_contact_json BEGIN
    INSERT INTO nwt_contacts(addr,peer_json,last_seen)
    VALUES(NEW.addr,json_remove(NEW.peer_json,'$.last_seen'),json_extract(NEW.peer_json,'$.last_seen'));
END;

-- Every insert path records when the row was queued.
CREATE TRIGGER stamp_queued_outbox AFTER INSERT ON outbox WHEN NEW.queued_ms IS NULL BEGIN
    UPDATE outbox SET queued_ms=CAST(unixepoch('subsec')*1000 AS INTEGER) WHERE id=NEW.id;
END;

-- 过期历史与有效队列分开计数。所有过期路径共用相同的上限，保留最近到期的 32 项。
CREATE TRIGGER trim_expired_outbox AFTER UPDATE OF state ON outbox
WHEN NEW.state='expired' AND OLD.state!='expired' BEGIN
    DELETE FROM outbox WHERE id IN (
        SELECT id FROM outbox WHERE thread=NEW.thread AND state='expired'
        ORDER BY expires_ms DESC,id DESC LIMIT -1 OFFSET 32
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
