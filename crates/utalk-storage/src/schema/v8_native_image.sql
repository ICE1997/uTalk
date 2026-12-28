-- Version 8: an incoming 内网通 inline image keeps the sender's device,
-- file ID and MD5 so the card can receive it again. NULL for every other
-- transfer and for rows written before this version.
ALTER TABLE attachments ADD COLUMN native_image TEXT
    CHECK (native_image IS NULL OR json_valid(native_image));
