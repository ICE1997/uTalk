-- Version 4: the queried peer fields become (generated) columns, and the
-- address book's observation time a plain column outside the peer JSON.
ALTER TABLE conversations ADD COLUMN nwt_uid TEXT
    GENERATED ALWAYS AS (json_extract(peer_json,'$.nwt_uid')) VIRTUAL;
ALTER TABLE conversations ADD COLUMN node TEXT
    GENERATED ALWAYS AS (json_extract(peer_json,'$.node')) VIRTUAL;
ALTER TABLE conversations ADD COLUMN nick TEXT
    GENERATED ALWAYS AS (json_extract(peer_json,'$.nick')) VIRTUAL;
ALTER TABLE conversations ADD COLUMN client TEXT
    GENERATED ALWAYS AS (json_extract(peer_json,'$.client')) VIRTUAL;
ALTER TABLE nwt_contacts ADD COLUMN nwt_uid TEXT
    GENERATED ALWAYS AS (json_extract(peer_json,'$.nwt_uid')) VIRTUAL;
ALTER TABLE nwt_contacts ADD COLUMN node TEXT
    GENERATED ALWAYS AS (json_extract(peer_json,'$.node')) VIRTUAL;
ALTER TABLE nwt_contacts ADD COLUMN nick TEXT
    GENERATED ALWAYS AS (json_extract(peer_json,'$.nick')) VIRTUAL;
ALTER TABLE nwt_contacts ADD COLUMN client TEXT
    GENERATED ALWAYS AS (json_extract(peer_json,'$.client')) VIRTUAL;
ALTER TABLE nwt_contacts ADD COLUMN last_seen INTEGER;
UPDATE nwt_contacts SET last_seen=json_extract(peer_json,'$.last_seen'),
    peer_json=json_remove(peer_json,'$.last_seen')
WHERE json_type(peer_json,'$.last_seen') IS NOT NULL;
