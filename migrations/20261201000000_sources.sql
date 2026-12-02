CREATE TABLE servers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    url TEXT NOT NULL,
    username TEXT,
    auth TEXT NOT NULL CHECK (auth IN ('apikey', 'token', 'password')),
    priority INTEGER NOT NULL DEFAULT 0,
    scrobbles_lastfm BOOLEAN NOT NULL DEFAULT FALSE,
    scrobbles_listenbrainz BOOLEAN NOT NULL DEFAULT FALSE,
    sync_marker TEXT,
    last_synced TEXT,
    date_added TEXT NOT NULL DEFAULT (DATETIME('now'))
);
CREATE TABLE sources (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('song', 'album', 'artist', 'playlist')),
    local_id TEXT NOT NULL,
    server_id TEXT REFERENCES servers(id) ON DELETE CASCADE,
    remote_id TEXT,
    path TEXT UNIQUE,
    download_file TEXT UNIQUE,
    download_requested BOOLEAN NOT NULL DEFAULT FALSE,
    download_bitrate INTEGER,
    size INTEGER,
    modified INTEGER,
    format TEXT,
    bitrate INTEGER,
    audio_hash TEXT,
    cover_id TEXT,
    synced_favorite BOOLEAN,
    manual BOOLEAN NOT NULL DEFAULT FALSE,
    UNIQUE (server_id, kind, remote_id),
    CHECK ((server_id IS NULL) = (remote_id IS NULL)),
    CHECK (server_id IS NOT NULL OR (kind = 'song' AND path IS NOT NULL AND download_file IS NULL)),
    CHECK (server_id IS NULL OR path IS NULL)
);
CREATE TABLE playlist_sync_entries (
    source_id TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    remote_song_id TEXT NOT NULL,
    PRIMARY KEY (source_id, position)
);

INSERT INTO sources (id, kind, local_id, path, size, modified, audio_hash)
SELECT id, 'song', id, file_path, file_size, file_modified, audio_hash
FROM songs
ORDER BY rowid;

CREATE INDEX idx_sources_local ON sources(local_id, kind);
CREATE INDEX idx_sources_audio_hash ON sources(audio_hash) WHERE audio_hash IS NOT NULL;

DROP INDEX IF EXISTS idx_songs_file_path;
DROP INDEX IF EXISTS idx_songs_file_path_unique;
DROP INDEX IF EXISTS idx_songs_audio_hash;
ALTER TABLE songs DROP COLUMN file_path;
ALTER TABLE songs DROP COLUMN file_size;
ALTER TABLE songs DROP COLUMN file_modified;
ALTER TABLE songs DROP COLUMN audio_hash;
ALTER TABLE songs ADD COLUMN mbid TEXT;
ALTER TABLE songs ADD COLUMN disc_number INTEGER;

ALTER TABLE events ADD COLUMN scrobble_server_id TEXT;
ALTER TABLE events ADD COLUMN scrobbled_at TEXT;

DROP INDEX IF EXISTS idx_playlist_songs_unique;

CREATE TABLE lyrics_next (
    song_id TEXT PRIMARY KEY,
    source TEXT NOT NULL CHECK(source IN ('embedded', 'lrclib', 'server', 'none')),
    synced BOOLEAN NOT NULL DEFAULT FALSE,
    instrumental BOOLEAN NOT NULL DEFAULT FALSE,
    content TEXT NOT NULL DEFAULT '',
    fetched_at TEXT NOT NULL DEFAULT (DATETIME('now')),
    FOREIGN KEY (song_id) REFERENCES songs(id) ON DELETE CASCADE ON UPDATE CASCADE
);
INSERT INTO lyrics_next (song_id, source, synced, instrumental, content, fetched_at)
SELECT song_id, source, synced, instrumental, content, fetched_at FROM lyrics;
DROP TABLE lyrics;
ALTER TABLE lyrics_next RENAME TO lyrics;

CREATE TRIGGER delete_song_sources
AFTER DELETE ON songs BEGIN
DELETE FROM sources WHERE kind = 'song' AND local_id = OLD.id;
END;
CREATE TRIGGER delete_album_sources
AFTER DELETE ON albums BEGIN
DELETE FROM sources WHERE kind = 'album' AND local_id = OLD.id;
END;
CREATE TRIGGER delete_artist_sources
AFTER DELETE ON artists BEGIN
DELETE FROM sources WHERE kind = 'artist' AND local_id = OLD.id;
END;
CREATE TRIGGER delete_playlist_sources
AFTER DELETE ON playlists BEGIN
DELETE FROM sources WHERE kind = 'playlist' AND local_id = OLD.id;
END;
