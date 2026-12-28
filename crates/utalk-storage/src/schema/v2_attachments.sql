-- Version 2: promote the queried fields of attachments.data to columns.
-- The rest of the serialized Transfer stays in `extra`.
CREATE TABLE attachments_v2 (
    message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    uid TEXT UNIQUE NOT NULL,
    stage TEXT NOT NULL CHECK (stage IN ('queued','waiting','transferring','completed',
        'cancelled','rejected','failed','expired')),
    name TEXT NOT NULL,
    size INTEGER NOT NULL CHECK (size>=0),
    image INTEGER NOT NULL DEFAULT 0 CHECK (image IN (0,1)),
    folder INTEGER NOT NULL DEFAULT 0 CHECK (folder IN (0,1)),
    outgoing INTEGER NOT NULL CHECK (outgoing IN (0,1)),
    done INTEGER NOT NULL DEFAULT 0,
    retained INTEGER NOT NULL DEFAULT 0,
    interrupted INTEGER NOT NULL DEFAULT 0 CHECK (interrupted IN (0,1)),
    acknowledged INTEGER NOT NULL DEFAULT 0 CHECK (acknowledged IN (0,1)),
    outbox_managed INTEGER NOT NULL DEFAULT 0 CHECK (outbox_managed IN (0,1)),
    classic_document TEXT,
    -- NULL without a group share, else group_share.durable.
    durable INTEGER CHECK (durable IN (0,1)),
    extra TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(extra))
);
INSERT INTO attachments_v2
SELECT message_id, uid,
    json_extract(data,'$.stage'),
    json_extract(data,'$.file.name'),
    json_extract(data,'$.file.size'),
    coalesce(json_extract(data,'$.file.image'),0),
    coalesce(json_extract(data,'$.folder'),0),
    coalesce(json_extract(data,'$.outgoing'),0),
    coalesce(json_extract(data,'$.done'),0),
    coalesce(json_extract(data,'$.retained'),0),
    coalesce(json_extract(data,'$.interrupted'),0),
    coalesce(json_extract(data,'$.image_acknowledged'),0),
    coalesce(json_extract(data,'$.outbox_managed'),0),
    json_extract(data,'$.classic_document'),
    CASE WHEN json_type(data,'$.group_share')='object'
         THEN coalesce(json_extract(data,'$.group_share.durable'),0) END,
    json_remove(data,'$.uid','$.stage','$.file.name','$.file.size','$.file.image','$.folder',
        '$.outgoing','$.done','$.retained','$.interrupted','$.image_acknowledged',
        '$.outbox_managed','$.classic_document','$.group_share.durable')
FROM attachments;
DROP TABLE attachments;
ALTER TABLE attachments_v2 RENAME TO attachments;
