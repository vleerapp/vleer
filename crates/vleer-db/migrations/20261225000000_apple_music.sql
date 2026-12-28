ALTER TABLE servers ADD COLUMN kind TEXT NOT NULL DEFAULT 'subsonic';

ALTER TABLE sources ADD COLUMN cover_applied TEXT;

CREATE TABLE pinned_catalog (
    kind TEXT NOT NULL,
    item_id TEXT NOT NULL,
    title TEXT NOT NULL,
    artist TEXT NOT NULL,
    artwork TEXT,
    release_date TEXT,
    PRIMARY KEY (kind, item_id)
);

ALTER TABLE sources ADD COLUMN apple_id TEXT;
ALTER TABLE sources ADD COLUMN apple_checked INTEGER NOT NULL DEFAULT 0;
CREATE TRIGGER forget_moved_apple_match
AFTER UPDATE OF local_id ON sources WHEN NEW.local_id IS NOT OLD.local_id BEGIN
UPDATE sources SET apple_id = NULL, apple_checked = 0 WHERE id = NEW.id;
END;
