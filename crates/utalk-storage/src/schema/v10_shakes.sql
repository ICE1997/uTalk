-- Version 10: 振屏 sent to or received from a 内网通 contact, for the line
-- shown in the conversation. Not messages: unread counts, search and exports
-- never see them. Times are milliseconds like messages.sent_at.
CREATE TABLE shakes (
    thread TEXT NOT NULL REFERENCES conversations(thread) ON DELETE CASCADE,
    mine INTEGER NOT NULL CHECK (mine IN (0, 1)),
    at INTEGER NOT NULL
);
