use super::{Database, collect_mapped};
use crate::models::{
    Cuid, Event, EventType, Item, ItemKind, LibraryEntry, PinnedItem, RecentItem, RecentItemRow,
    Toggleable,
};
use anyhow::Result;
use rusqlite::{OptionalExtension, params};

fn kind_name(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Song => "Song",
        ItemKind::Album => "Album",
        ItemKind::Artist => "Artist",
        ItemKind::Playlist => "Playlist",
    }
}

impl Database {
    pub fn get_library_recent(&self, limit: i64) -> Result<Vec<LibraryEntry>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            r#"
            SELECT kind, id, title, subtitle, image_id, added FROM (
                SELECT 'Album' AS kind, al.id AS id, al.title AS title,
                    (SELECT GROUP_CONCAT(name, ', ') FROM (
                        SELECT ar.name FROM albums_artists aa JOIN artists ar ON aa.artist_id = ar.id
                        WHERE aa.album_id = al.id ORDER BY aa.position)) AS subtitle,
                    al.image_id AS image_id,
                    (SELECT MAX(s.date_added) FROM songs s WHERE s.album_id = al.id) AS added,
                    0 AS rank
                FROM albums al
                UNION ALL
                SELECT 'Playlist', p.id, p.name, NULL, p.image_id, p.date_created, 1
                FROM playlists p
                UNION ALL
                SELECT 'Artist', ar.id, ar.name, NULL, ar.image_id,
                    (SELECT MAX(s.date_added) FROM songs s
                     JOIN songs_artists sa ON sa.song_id = s.id WHERE sa.artist_id = ar.id), 2
                FROM artists ar
                UNION ALL
                SELECT 'Genre', g.id, g.name, NULL, g.image_id,
                    (SELECT MAX(s.date_added) FROM songs s
                     JOIN songs_genres sg ON sg.song_id = s.id WHERE sg.genre_id = g.id), 3
                FROM genres g
                UNION ALL
                SELECT 'Song', s.id, s.title,
                    (SELECT GROUP_CONCAT(name, ', ') FROM (
                        SELECT ar.name FROM songs_artists sa JOIN artists ar ON sa.artist_id = ar.id
                        WHERE sa.song_id = s.id ORDER BY sa.position)),
                    s.image_id, s.date_added, 4
                FROM songs s
            )
            WHERE added IS NOT NULL
            ORDER BY added DESC, rank ASC
            LIMIT ?1
            "#,
        )?;
        let rows = stmt
            .query_map(params![limit], |row| {
                Ok(LibraryEntry {
                    kind: row.get(0)?,
                    id: row.get(1)?,
                    title: row.get(2)?,
                    subtitle: row.get(3)?,
                    image_id: row.get(4)?,
                    added: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn get_recently_added(&self, limit: i64) -> Result<Vec<RecentItem>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            r#"
            WITH recent_songs AS (
                SELECT s.rowid AS rowid, s.id, s.title, s.album_id, s.image_id, s.date_added, s.date
                FROM songs s
            ),
            image_groups AS (
                SELECT
                    COALESCE('album_' || rs.album_id, rs.image_id, 'no_image_' || rs.id) AS group_key,
                    rs.image_id,
                    rs.album_id,
                    MAX(rs.rowid) AS latest_rowid,
                    MAX(rs.date_added) AS latest_added,
                    COUNT(*) AS song_count,
                    rs.id AS first_song_id
                FROM recent_songs rs
                GROUP BY group_key
            )
            SELECT
                ig.song_count,
                ig.first_song_id,
                s.title AS first_song_title,
                COALESCE(al.image_id, ig.image_id) AS image_id,
                s.date AS first_year,
                ig.album_id,
                al.title AS album_title,
                (SELECT ar.name FROM songs_artists sa JOIN artists ar ON sa.artist_id = ar.id
                 WHERE sa.song_id = s.id ORDER BY sa.position LIMIT 1) AS artist_name
            FROM image_groups ig
            JOIN songs s ON ig.first_song_id = s.id
            LEFT JOIN albums al ON ig.album_id = al.id
            ORDER BY ig.latest_added DESC, ig.latest_rowid DESC
            LIMIT ?1
            "#,
        )?;
        let rows = stmt
            .query_map(params![limit], RecentItemRow::from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().map(|r| r.into_recent_item()).collect())
    }

    pub fn get_recently_played(&self, limit: i64) -> Result<Vec<RecentItem>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            r#"
            WITH recent_song_plays AS (
                SELECT song_id, MAX(timestamp) AS most_recent_date
                FROM events
                WHERE event_type = ?1
                GROUP BY song_id
                ORDER BY most_recent_date DESC
                LIMIT ?2
            )
            SELECT
                1 AS song_count,
                s.id AS first_song_id,
                s.title AS first_song_title,
                s.image_id,
                s.date AS first_year,
                s.album_id,
                al.title AS album_title,
                (SELECT ar.name FROM songs_artists sa JOIN artists ar ON sa.artist_id = ar.id
                 WHERE sa.song_id = s.id ORDER BY sa.position LIMIT 1) AS artist_name
            FROM recent_song_plays rsp
            JOIN songs s ON rsp.song_id = s.id
            LEFT JOIN albums al ON s.album_id = al.id
            ORDER BY rsp.most_recent_date DESC
            "#,
        )?;
        let rows = stmt
            .query_map(params!["PLAY", limit], RecentItemRow::from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().map(|r| r.into_recent_item()).collect())
    }

    pub fn get_pinned(&self) -> Vec<PinnedItem> {
        let run = || -> Result<Vec<PinnedItem>> {
            let conn = self.conn.lock();
            collect_mapped::<PinnedItem, _>(
                &conn,
                r#"
                SELECT id, title AS name, image_id, 'Song' AS item_type
                FROM songs WHERE pinned = TRUE
                UNION ALL
                SELECT id, title AS name, image_id, 'Album' AS item_type
                FROM albums WHERE pinned = TRUE
                UNION ALL
                SELECT id, name AS name, image_id, 'Artist' AS item_type
                FROM artists WHERE pinned = TRUE
                UNION ALL
                SELECT id, name AS name, image_id, 'Playlist' AS item_type
                FROM playlists WHERE pinned = TRUE
                UNION ALL
                SELECT item_id AS id, title AS name, artwork AS image_id,
                       'Catalog' || kind AS item_type
                FROM pinned_catalog
                ORDER BY name COLLATE NOCASE
                "#,
                [],
                PinnedItem::from_row,
            )
        };
        run().unwrap_or_default()
    }

    pub fn set_catalog_pinned(&self, item: &Item, pinned: bool) -> Result<()> {
        let conn = self.conn.lock();
        if pinned {
            conn.execute(
                "INSERT OR REPLACE INTO pinned_catalog
                 (kind, item_id, title, artist, artwork, release_date)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    kind_name(item.kind),
                    item.id,
                    item.title,
                    item.artist,
                    item.artwork,
                    item.release_date
                ],
            )?;
        } else {
            conn.execute(
                "DELETE FROM pinned_catalog WHERE kind = ?1 AND item_id = ?2",
                params![kind_name(item.kind), item.id],
            )?;
        }
        Ok(())
    }

    pub fn catalog_pin(&self, kind: ItemKind, id: &str) -> Option<Item> {
        self.conn
            .lock()
            .query_row(
                "SELECT title, artist, artwork, release_date FROM pinned_catalog
                 WHERE kind = ?1 AND item_id = ?2",
                params![kind_name(kind), id],
                |row| {
                    Ok(Item {
                        artist: row.get(1)?,
                        artwork: row.get(2)?,
                        release_date: row.get(3)?,
                        ..Item::new(kind, id.to_string(), row.get(0)?)
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
    }

    #[allow(dead_code)]
    pub fn get_events_by_type(&self, event_type: EventType) -> Result<Vec<Event>> {
        let conn = self.conn.lock();
        collect_mapped::<Event, _>(
            &conn,
            "SELECT * FROM events WHERE event_type = ?1 ORDER BY timestamp DESC, rowid DESC",
            params![event_type.as_str()],
            Event::from_row,
        )
    }

    pub fn insert_event(
        &self,
        event_type: EventType,
        song_id: &Cuid,
        playlist_id: Option<&Cuid>,
        position: Option<i64>,
        unix_seconds: f64,
    ) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO events (id, event_type, song_id, playlist_id, position, timestamp)
             VALUES (?1, ?2, ?3, ?4, ?5, STRFTIME('%Y-%m-%d %H:%M:%f', ?6, 'unixepoch'))",
            params![
                Cuid::new(),
                event_type.as_str(),
                song_id,
                playlist_id,
                position,
                unix_seconds
            ],
        )?;
        Ok(())
    }

    pub fn set_favorite<T: Toggleable>(&self, id: &Cuid, favorite: bool) -> Result<()> {
        let sql = format!(
            "UPDATE {} SET favorite = ?1 WHERE {} = ?2",
            T::TABLE,
            T::ID_COL
        );
        self.conn.lock().execute(&sql, params![favorite, id])?;
        self.edited();
        Ok(())
    }

    pub fn set_pinned<T: Toggleable>(&self, id: &Cuid, pinned: bool) -> Result<()> {
        let sql = format!(
            "UPDATE {} SET pinned = ?1 WHERE {} = ?2",
            T::TABLE,
            T::ID_COL
        );
        let conn = self.conn.lock();
        conn.execute(&sql, params![pinned, id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {

    use crate::db::test_util::*;
    use crate::db::{BatchTrack, ScanCache};
    use crate::models::RecentItem;

    #[test]
    fn recently_added_albums_come_first_by_default() {
        let (db, path) = named_db("album_recency");
        db.upsert_tracks(
            &[
                BatchTrack {
                    audio_hash: "1",
                    album: Some("Old"),
                    ..track("/music/old.flac", false)
                },
                BatchTrack {
                    audio_hash: "2",
                    album: Some("New"),
                    ..track("/music/new.flac", false)
                },
            ],
            &mut ScanCache::default(),
        )
        .unwrap();

        let albums = db.get_albums("", 0, 10).unwrap();
        let titles: Vec<&str> = albums.iter().map(|a| a.title.as_str()).collect();
        assert_eq!(titles, ["New", "Old"]);
        cleanup(&path);
    }

    #[test]
    fn recently_added_items_surfaces_the_newest_song_of_each_group() {
        let (db, path) = named_db("recent_items");
        db.upsert_tracks(
            &[
                BatchTrack {
                    audio_hash: "1",
                    ..track("/music/1.flac", false)
                },
                BatchTrack {
                    audio_hash: "2",
                    ..track("/music/2.flac", false)
                },
            ],
            &mut ScanCache::default(),
        )
        .unwrap();

        let items = db.get_recently_added(10).unwrap();
        assert_eq!(items.len(), 2, "each song has its own image group here");
        let RecentItem::Song { id: first, .. } = &items[0] else {
            panic!("expected a song item");
        };
        let RecentItem::Song { id: second, .. } = &items[1] else {
            panic!("expected a song item");
        };
        assert_eq!(*first, song_id_for(&db, "/music/2.flac"));
        assert_eq!(*second, song_id_for(&db, "/music/1.flac"));
        cleanup(&path);
    }

    #[test]
    fn recently_added_merges_an_album_whose_songs_carry_different_images() {
        let (db, path) = named_db("recent_split_images");
        db.upsert_tracks(
            &[
                BatchTrack {
                    audio_hash: "1",
                    album: Some("Bloom"),
                    ..track("/music/1.flac", false)
                },
                BatchTrack {
                    audio_hash: "2",
                    album: Some("Bloom"),
                    ..track("/music/2.flac", false)
                },
            ],
            &mut ScanCache::default(),
        )
        .unwrap();
        let first = song_id_for(&db, "/music/1.flac");
        {
            let conn = db.conn.lock();
            conn.execute_batch("INSERT INTO images (id, data) VALUES ('a', x'00'), ('b', x'01');")
                .unwrap();
            conn.execute(
                "UPDATE songs SET image_id = CASE WHEN id = ?1 THEN 'a' ELSE 'b' END",
                rusqlite::params![first],
            )
            .unwrap();
        }

        let items = db.get_recently_added(10).unwrap();
        assert_eq!(items.len(), 1);
        cleanup(&path);
    }

    #[test]
    fn play_history_keeps_song_details_after_the_song_is_gone() {
        let (db, path) = named_db("event_snapshot");
        db.upsert_tracks(
            &[BatchTrack {
                artists: &["Ellis"],
                album: Some("Dawn"),
                ..track("/music/1.flac", false)
            }],
            &mut ScanCache::default(),
        )
        .unwrap();
        let song = song_id_for(&db, "/music/1.flac");
        db.insert_event(crate::models::EventType::Play, &song, None, None, 0.0)
            .unwrap();
        db.conn.lock().execute("DELETE FROM songs", []).unwrap();

        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM events WHERE title = 'Title' AND artist = 'Ellis'
                   AND album = 'Dawn' AND duration = 180000",
            ),
            1
        );
        cleanup(&path);
    }

    #[test]
    fn a_catalog_item_can_be_pinned_and_unpinned() {
        let (db, path) = crate::db::test_util::named_db("catalog_pin");
        let mut album =
            crate::models::Item::new(crate::models::ItemKind::Album, "123".into(), "Dune".into());
        album.artist = "Hans Zimmer".into();
        db.set_catalog_pinned(&album, true).unwrap();
        db.set_catalog_pinned(&album, true).unwrap();

        let pinned = db.get_pinned();
        assert_eq!(pinned.len(), 1);
        assert_eq!(pinned[0].item_type, "CatalogAlbum");
        assert_eq!(db.catalog_pin(album.kind, "123"), Some(album.clone()));
        assert_eq!(db.catalog_pin(crate::models::ItemKind::Artist, "123"), None);

        db.set_catalog_pinned(&album, false).unwrap();
        assert!(db.get_pinned().is_empty());
        crate::db::test_util::cleanup(&path);
    }
}
