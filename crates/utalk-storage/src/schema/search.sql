-- Full text triggers, created only when SQLite has FTS5. The external
-- content table message_fts itself is created by the baseline migration.
CREATE TRIGGER search_insert AFTER INSERT ON messages BEGIN
    INSERT INTO message_fts(rowid,body) VALUES(new.id,new.body);
END;
CREATE TRIGGER search_delete AFTER DELETE ON messages BEGIN
    INSERT INTO message_fts(message_fts,rowid,body) VALUES('delete',old.id,old.body);
END;
CREATE TRIGGER search_edit AFTER UPDATE OF body ON messages BEGIN
    INSERT INTO message_fts(message_fts,rowid,body) VALUES('delete',old.id,old.body);
    INSERT INTO message_fts(rowid,body) VALUES(new.id,new.body);
END;
