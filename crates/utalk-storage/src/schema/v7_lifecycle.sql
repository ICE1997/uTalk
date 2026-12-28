-- Version 7: remember when a group post was first seen so the replay
-- guard can follow the history retention instead of growing forever.
CREATE TABLE received_posts_v7 (
    thread TEXT NOT NULL, author TEXT NOT NULL, post TEXT NOT NULL,
    seen_at INTEGER NOT NULL DEFAULT (unixepoch()*1000),
    PRIMARY KEY(thread,author,post)
);
INSERT INTO received_posts_v7(thread,author,post) SELECT thread,author,post FROM received_posts;
DROP TABLE received_posts;
ALTER TABLE received_posts_v7 RENAME TO received_posts;
