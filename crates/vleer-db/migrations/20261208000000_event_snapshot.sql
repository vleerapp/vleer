ALTER TABLE events ADD COLUMN title TEXT;
ALTER TABLE events ADD COLUMN artist TEXT;
ALTER TABLE events ADD COLUMN album TEXT;
ALTER TABLE events ADD COLUMN duration INTEGER;

UPDATE events SET (title, artist, album, duration) = (
    SELECT s.title,
           (SELECT GROUP_CONCAT(name, ', ')
            FROM (SELECT ar.name FROM songs_artists sa
                  JOIN artists ar ON ar.id = sa.artist_id
                  WHERE sa.song_id = s.id ORDER BY sa.position)),
           (SELECT al.title FROM albums al WHERE al.id = s.album_id),
           s.duration
    FROM songs s WHERE s.id = events.song_id
);

CREATE TRIGGER snapshot_event_song
AFTER INSERT ON events BEGIN
UPDATE events SET (title, artist, album, duration) = (
    SELECT s.title,
           (SELECT GROUP_CONCAT(name, ', ')
            FROM (SELECT ar.name FROM songs_artists sa
                  JOIN artists ar ON ar.id = sa.artist_id
                  WHERE sa.song_id = s.id ORDER BY sa.position)),
           (SELECT al.title FROM albums al WHERE al.id = s.album_id),
           s.duration
    FROM songs s WHERE s.id = NEW.song_id
)
WHERE rowid = NEW.rowid;
END;
