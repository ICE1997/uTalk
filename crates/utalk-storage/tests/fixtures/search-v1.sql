CREATE VIRTUAL TABLE message_fts USING fts5(body,content='messages',content_rowid='id',tokenize='trigram');
CREATE TRIGGER search_insert AFTER INSERT ON messages BEGIN
    INSERT INTO message_fts(rowid,body) VALUES(new.id,new.body);
END;
CREATE TRIGGER search_delete AFTER DELETE ON messages BEGIN
    INSERT INTO message_fts(message_fts,rowid,body) VALUES('delete',old.id,old.body);
END;
INSERT INTO message_fts(message_fts) VALUES('rebuild');
