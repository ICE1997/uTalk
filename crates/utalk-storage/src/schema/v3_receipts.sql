-- Version 3: per-member receipts and mentions of a group post become rows.
-- message_context.details keeps the post id, author, document and reply.
CREATE TABLE message_deliveries (
    message_id INTEGER NOT NULL REFERENCES message_context(id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position>=0),
    member TEXT NOT NULL,
    nick TEXT NOT NULL,
    joined INTEGER NOT NULL DEFAULT 1 CHECK (joined IN (0,1)),
    status TEXT NOT NULL,
    uid TEXT,
    individual INTEGER NOT NULL DEFAULT 0 CHECK (individual IN (0,1)),
    summary TEXT CHECK (summary IS NULL OR json_valid(summary)),
    PRIMARY KEY (message_id, position)
) WITHOUT ROWID;
CREATE TABLE message_mentions (
    message_id INTEGER NOT NULL REFERENCES message_context(id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position>=0),
    member TEXT NOT NULL,
    PRIMARY KEY (message_id, position)
) WITHOUT ROWID;
INSERT INTO message_deliveries
SELECT x.id, d.key,
    coalesce(json_extract(d.value,'$.member.id'),''),
    coalesce(json_extract(d.value,'$.member.nick'),''),
    coalesce(json_extract(d.value,'$.member.joined'),1),
    coalesce(json_extract(d.value,'$.status'),''),
    json_extract(d.value,'$.uid'),
    coalesce(json_extract(d.value,'$.individual'),0),
    json_extract(d.value,'$.summary')
FROM message_context x, json_each(x.details,'$.deliveries') d
WHERE json_valid(x.details) AND json_type(x.details,'$.deliveries')='array';
INSERT INTO message_mentions
SELECT x.id, j.key, j.value
FROM message_context x, json_each(x.details,'$.mentions') j
WHERE json_valid(x.details) AND json_type(x.details,'$.mentions')='array' AND j.type='text';
UPDATE message_context SET details=json_remove(details,'$.mentions','$.deliveries')
WHERE json_valid(details);
