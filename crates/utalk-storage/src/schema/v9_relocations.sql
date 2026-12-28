-- Version 9: each time a 内网通 device's thread followed it to a new address,
-- for the line shown in the conversation. Not messages: unread counts, search
-- and exports never see them. Times are milliseconds like messages.sent_at.
CREATE TABLE relocations (
    thread TEXT NOT NULL REFERENCES conversations(thread) ON DELETE CASCADE,
    from_ip TEXT NOT NULL,
    to_ip TEXT NOT NULL,
    at INTEGER NOT NULL
);
