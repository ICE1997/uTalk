-- Version 11: MCP send records, so a send_id stays queryable and a repeated
-- request_id is not sent twice after uTalk restarts. Links only: no text,
-- no file path. Kept for 24 hours.
CREATE TABLE mcp_sends (
    send_id TEXT PRIMARY KEY,
    -- The authorized client (grant) that made the request.
    owner TEXT NOT NULL,
    request_id TEXT,
    -- SHA-256 of the request content, to tell a retry from a conflict.
    digest BLOB NOT NULL CHECK (length(digest) = 32),
    thread TEXT NOT NULL,
    -- The client-visible conversation_id of the grant scope.
    conversation TEXT NOT NULL,
    kind TEXT NOT NULL,
    tool TEXT NOT NULL,
    status TEXT NOT NULL,
    -- The outgoing transfer of a direct attachment.
    transfer_uid TEXT,
    -- The message row of a group attachment post.
    message_id INTEGER,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    -- NULLs are distinct: requests without a request_id never collide.
    UNIQUE (owner, request_id)
);
