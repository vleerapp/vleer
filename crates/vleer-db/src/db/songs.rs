use super::{Database, SONG_PATH_COLUMN, collect_mapped};
use crate::models::{Cuid, Item, LibraryFile, Song, SongListItem, SongSort, StoredLyrics};
use anyhow::Result;
use rusqlite::{OptionalExtension, ToSql, params};
use std::collections::{HashMap, HashSet};

impl Database {
    pub fn hold_song(&self, mut song: Song, item: Item) {
        let mut held = self.held.write();
        if let Some((known, _)) = held.get(&song.id) {
            song.lufs = song.lufs.or(known.lufs);
        }
        held.insert(song.id.clone(), (song, item));
    }

    pub fn held_item(&self, id: &Cuid) -> Option<Item> {
        self.held.read().get(id).map(|(_, item)| item.clone())
    }

    pub fn get_song(&self, id: &Cuid) -> Result<Option<Song>> {
        if let Some((song, _)) = self.held.read().get(id) {
            return Ok(Some(song.clone()));
        }
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT s.*, {SONG_PATH_COLUMN},
                    (SELECT GROUP_CONCAT(name, ',') FROM (SELECT ar.name FROM songs_artists sa JOIN artists ar ON sa.artist_id = ar.id WHERE sa.song_id = s.id ORDER BY sa.position)) AS artists,
                    (SELECT GROUP_CONCAT(g.name, ',') FROM songs_genres sg JOIN genres g ON sg.genre_id = g.id WHERE sg.song_id = s.id) AS genres
             FROM songs s
             WHERE s.id = ?1"
        ))?;
        let mut row = stmt.query_row(params![id], Song::from_row).optional()?;
        if let Some(song) = row.as_mut() {
            song.file_path = existing_local_path(&conn, &song.id, song.file_path.take())?;
        }
        Ok(row)
    }

    pub fn get_song_by_path(&self, file_path: &str) -> Result<Option<Song>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT s.*, {SONG_PATH_COLUMN},
                    (SELECT GROUP_CONCAT(name, ',') FROM (SELECT ar.name FROM songs_artists sa JOIN artists ar ON sa.artist_id = ar.id WHERE sa.song_id = s.id ORDER BY sa.position)) AS artists,
                    (SELECT GROUP_CONCAT(g.name, ',') FROM songs_genres sg JOIN genres g ON sg.genre_id = g.id WHERE sg.song_id = s.id) AS genres
             FROM songs s
             WHERE s.id = (SELECT local_id FROM sources WHERE path = ?1)"
        ))?;
        let row = stmt
            .query_row(params![file_path], Song::from_row)
            .optional()?;
        Ok(row)
    }

    pub fn get_local_file_state(&self, path: &str) -> Result<Option<(i64, i64)>> {
        let conn = self.conn.lock();
        let state = conn
            .prepare_cached(
                "SELECT COALESCE(size, 0), COALESCE(modified, 0) FROM sources WHERE path = ?1",
            )?
            .query_row(params![path], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        Ok(state)
    }

    pub fn get_songs(
        &self,
        query: Option<&str>,
        sort: SongSort,
        ascending: bool,
        offset: i64,
        limit: i64,
    ) -> Result<Vec<SongListItem>> {
        let has_query = query.map(|q| !q.trim().is_empty()).unwrap_or(false);

        if !has_query {
            let order_clause = song_order(sort, ascending);
            let sql = format!(
                "SELECT s.id, s.title,
                        (SELECT GROUP_CONCAT(name, ', ') FROM (SELECT ar.name FROM songs_artists sa JOIN artists ar ON sa.artist_id = ar.id WHERE sa.song_id = s.id ORDER BY sa.position)) AS artist_name,
                        al.title AS album_title,
                        s.album_id, s.duration, s.image_id,
                        (SELECT GROUP_CONCAT(g.name, ', ') FROM songs_genres sg JOIN genres g ON sg.genre_id = g.id WHERE sg.song_id = s.id) AS genres
                 FROM songs s
                 LEFT JOIN albums al ON s.album_id = al.id
                 ORDER BY {order_clause}
                 LIMIT ?1 OFFSET ?2"
            );
            let conn = self.conn.lock();
            return collect_mapped::<SongListItem, _>(
                &conn,
                &sql,
                params![limit, offset],
                SongListItem::from_row,
            );
        }

        let q = query.unwrap().trim();
        let page_ids: Vec<Cuid> = {
            let index = self.search_index.lock();
            index
                .fuzzy_song_ids(q)
                .into_iter()
                .skip(offset as usize)
                .take(limit as usize)
                .map(|(_, id)| id)
                .collect()
        };
        let conn = self.conn.lock();
        fetch_songs_by_ids(&conn, &page_ids)
    }

    pub fn get_song_dates(&self) -> Result<Vec<(Cuid, String)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached("SELECT id, date FROM songs WHERE date IS NOT NULL")?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn get_songs_by_ids(&self, ids: &[Cuid]) -> Result<Vec<Song>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = (1..=ids.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT s.*, {SONG_PATH_COLUMN},
                    (SELECT GROUP_CONCAT(name, ',') FROM (SELECT ar.name FROM songs_artists sa JOIN artists ar ON sa.artist_id = ar.id WHERE sa.song_id = s.id ORDER BY sa.position)) AS artists,
                    (SELECT GROUP_CONCAT(g.name, ',') FROM songs_genres sg JOIN genres g ON sg.genre_id = g.id WHERE sg.song_id = s.id) AS genres
             FROM songs s
             WHERE s.id IN ({placeholders})"
        );
        let conn = self.conn.lock();
        let params: Vec<&dyn ToSql> = ids.iter().map(|id| id as &dyn ToSql).collect();
        let mut songs = collect_mapped::<Song, _>(&conn, &sql, params.as_slice(), Song::from_row)?;
        let held = self.held.read();
        songs.extend(
            ids.iter()
                .filter_map(|id| held.get(id).map(|(song, _)| song.clone())),
        );
        Ok(songs)
    }

    pub fn count_songs(&self, query: Option<&str>) -> Result<i64> {
        let trimmed = query.map(|q| q.trim()).filter(|q| !q.is_empty());
        let Some(q) = trimmed else {
            let conn = self.conn.lock();
            let count: i64 = conn
                .prepare_cached("SELECT COUNT(*) FROM songs")?
                .query_row([], |row| row.get(0))?;
            return Ok(count);
        };
        let index = self.search_index.lock();
        Ok(index.fuzzy_song_ids(q).len() as i64)
    }

    pub fn get_song_ids(
        &self,
        query: &str,
        sort: SongSort,
        ascending: bool,
        offset: i64,
    ) -> Result<Vec<Cuid>> {
        let query = query.trim();
        let has_query = !query.is_empty();

        if !has_query {
            let order_clause = song_order(sort, ascending);
            let sql = format!(
                "SELECT s.id
                 FROM songs s
                 LEFT JOIN albums al ON s.album_id = al.id
                 ORDER BY {order_clause}
                 LIMIT -1 OFFSET ?1"
            );
            let conn = self.conn.lock();
            let mut stmt = conn.prepare_cached(&sql)?;
            let rows = stmt
                .query_map(params![offset], |row| row.get::<_, Cuid>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            return Ok(rows);
        }

        let index = self.search_index.lock();
        Ok(index
            .fuzzy_song_ids(query)
            .into_iter()
            .skip(offset as usize)
            .map(|(_, id)| id)
            .collect())
    }

    pub fn get_song_paths(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached("SELECT path FROM sources WHERE path IS NOT NULL")?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn get_song_file_states(&self) -> Result<Vec<(String, i64, i64)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT path, COALESCE(size, 0), COALESCE(modified, 0)
             FROM sources WHERE path IS NOT NULL",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn get_song_omm_ids(&self, song_id: &Cuid) -> Result<(Option<String>, Option<String>)> {
        let conn = self.conn.lock();
        let ids = conn
            .prepare_cached(
                "SELECT 'omm:song:' || NULLIF(s.omm_id, ''),
                        (SELECT 'omm:artist:' || NULLIF(ar.omm_id, '') FROM songs_artists sa
                         JOIN artists ar ON ar.id = sa.artist_id
                         WHERE sa.song_id = s.id AND NULLIF(ar.omm_id, '') IS NOT NULL
                         ORDER BY sa.position LIMIT 1)
                 FROM songs s WHERE s.id = ?1",
            )?
            .query_row(params![song_id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        Ok(ids.unwrap_or((None, None)))
    }

    pub fn get_lyrics(&self, song_id: &Cuid, retry_days: u32) -> Result<Option<StoredLyrics>> {
        let conn = self.conn.lock();
        let row = conn
            .prepare_cached(
                "SELECT source, synced, instrumental, content,
                        fetched_at < DATETIME('now', '-' || ?2 || ' days') AS stale
                 FROM lyrics WHERE song_id = ?1",
            )?
            .query_row(params![song_id, retry_days], |row| {
                Ok(StoredLyrics {
                    source: row.get("source")?,
                    synced: row.get("synced")?,
                    instrumental: row.get("instrumental")?,
                    content: row.get("content")?,
                    stale: row.get("stale")?,
                })
            })
            .optional()?;
        Ok(row)
    }

    pub fn upsert_lyrics(
        &self,
        song_id: &Cuid,
        source: &str,
        synced: bool,
        instrumental: bool,
        content: &str,
    ) -> Result<()> {
        let conn = self.conn.lock();
        conn.prepare_cached(
            "INSERT INTO lyrics (song_id, source, synced, instrumental, content, fetched_at)
             VALUES (?1, ?2, ?3, ?4, ?5, DATETIME('now'))
             ON CONFLICT(song_id) DO UPDATE SET
                source = excluded.source,
                synced = excluded.synced,
                instrumental = excluded.instrumental,
                content = excluded.content,
                fetched_at = excluded.fetched_at",
        )?
        .execute(params![song_id, source, synced, instrumental, content])?;
        Ok(())
    }

    pub fn delete_song(&self, id: &Cuid) -> Result<()> {
        {
            let conn = self.conn.lock();
            conn.execute(
                "DELETE FROM playlist_sync_entries WHERE EXISTS (
                     SELECT 1 FROM sources song, sources playlist
                     WHERE song.kind = 'song' AND song.local_id = ?1 AND song.server_id IS NOT NULL
                       AND playlist.id = playlist_sync_entries.source_id
                       AND playlist.server_id = song.server_id
                       AND song.remote_id = playlist_sync_entries.remote_song_id)",
                params![id],
            )?;
            conn.execute("DELETE FROM songs WHERE id = ?1", params![id])?;
        }
        self.rebuild_search_index();
        Ok(())
    }

    pub fn get_library_files_in_dir(&self, dir: &str) -> Result<Vec<LibraryFile>> {
        let (dir, prefix, len) = dir_patterns(dir);
        let conn = self.conn.lock();
        collect_mapped(
            &conn,
            "SELECT s.id, s.title,
                    COALESCE((SELECT GROUP_CONCAT(name, ', ') FROM (SELECT ar.name FROM songs_artists sa JOIN artists ar ON sa.artist_id = ar.id WHERE sa.song_id = s.id ORDER BY sa.position)), ''),
                    COALESCE(al.title, ''),
                    s.album_id,
                    s.image_id,
                    src.path
             FROM sources src
             JOIN songs s ON src.kind = 'song' AND s.id = src.local_id
             LEFT JOIN albums al ON al.id = s.album_id
             WHERE src.path = ?1 OR substr(src.path, 1, ?3) = ?2",
            params![dir, prefix, len],
            |row| {
                Ok(LibraryFile {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    artist: row.get(2)?,
                    album: row.get(3)?,
                    album_id: row.get(4)?,
                    image_id: row.get(5)?,
                    file_path: row.get(6)?,
                })
            },
        )
    }

    pub fn rebase_songs_dir(&self, old: &str, new: &str) -> Result<usize> {
        let (old, prefix, len) = dir_patterns(old);
        let new = new.trim_end_matches(std::path::MAIN_SEPARATOR);
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let moved = tx.execute(
            "UPDATE OR IGNORE sources SET path = ?3 || substr(path, ?4)
             WHERE path = ?1 OR substr(path, 1, ?5) = ?2",
            params![old, prefix, new, len, len],
        )?;
        let left: i64 = tx.query_row(
            "SELECT COUNT(*) FROM sources WHERE path = ?1 OR substr(path, 1, ?3) = ?2",
            params![old, prefix, len],
            |row| row.get(0),
        )?;
        if left > 0 {
            anyhow::bail!("{left} song(s) collide with existing paths under {new}");
        }
        tx.commit()?;
        Ok(moved)
    }

    pub fn delete_songs_in_dir(&self, dir: &str) -> Result<usize> {
        let dir = dir.trim_end_matches('/');
        let escaped = dir
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let prefix = format!("{escaped}/%");
        let paths = {
            let conn = self.conn.lock();
            let mut stmt = conn.prepare_cached(
                "SELECT path FROM sources WHERE path = ?1 OR path LIKE ?2 ESCAPE '\\'",
            )?;
            stmt.query_map(params![dir, prefix], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        self.delete_local_files(&paths)
    }

    pub fn delete_local_files(&self, paths: &[String]) -> Result<usize> {
        let mut deleted = 0;
        {
            let mut conn = self.conn.lock();
            let tx = conn.transaction()?;
            let mut affected = HashSet::new();
            for path in paths {
                affected.extend(remove_local_source(&tx, path)?);
            }
            for id in affected {
                deleted += tx
                    .prepare_cached(
                        "DELETE FROM songs WHERE id = ?1 AND NOT EXISTS (
                             SELECT 1 FROM sources WHERE kind = 'song' AND local_id = ?1)",
                    )?
                    .execute(params![id])?;
            }
            tx.commit()?;
        }
        if deleted > 0 {
            self.rebuild_search_index();
        }
        Ok(deleted)
    }

    pub fn prune_redundant_sources(&self, gone: &[String]) -> Result<HashSet<String>> {
        let gone_set: HashSet<&str> = gone.iter().map(String::as_str).collect();
        let mut pruned = HashSet::new();
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        for path in gone {
            if std::path::Path::new(path).exists() {
                continue;
            }
            let others = tx
                .prepare_cached(
                    "SELECT other.path
                     FROM sources src
                     JOIN sources other ON other.kind = 'song'
                          AND other.local_id = src.local_id AND other.id <> src.id
                     WHERE src.path = ?1 AND other.path IS NOT NULL",
                )?
                .query_map(params![path], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let replaceable = others.iter().any(|other| {
                !gone_set.contains(other.as_str()) && std::path::Path::new(other).exists()
            });
            if replaceable {
                remove_local_source(&tx, path)?;
                pruned.insert(path.clone());
            }
        }
        tx.commit()?;
        Ok(pruned)
    }
}

fn remove_local_source(conn: &rusqlite::Connection, path: &str) -> Result<Option<Cuid>> {
    let removed: Option<(Cuid, i64)> = conn
        .prepare_cached("DELETE FROM sources WHERE path = ?1 RETURNING local_id, rowid")?
        .query_row(params![path], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let Some((song_id, rowid)) = removed else {
        return Ok(None);
    };
    conn.prepare_cached(
        "UPDATE servers SET sync_marker = '' WHERE id IN (
             SELECT server_id FROM sources WHERE kind = 'song' AND local_id = ?1)",
    )?
    .execute(params![song_id])?;
    conn.prepare_cached(
        "UPDATE sources SET size = NULL, modified = NULL
         WHERE kind = 'song' AND local_id = ?1 AND server_id IS NULL
           AND (SELECT MIN(rowid) FROM sources
                WHERE kind = 'song' AND local_id = ?1 AND server_id IS NULL) > ?2",
    )?
    .execute(params![song_id, rowid])?;
    Ok(Some(song_id))
}

pub(super) fn existing_local_path(
    conn: &rusqlite::Connection,
    song_id: &Cuid,
    preferred: Option<String>,
) -> Result<Option<String>> {
    let exists = |path: &String| std::path::Path::new(path).exists();
    if preferred.as_ref().is_none_or(exists) {
        return Ok(preferred);
    }
    let paths = conn
        .prepare_cached(
            "SELECT path FROM sources
             WHERE kind = 'song' AND local_id = ?1 AND path IS NOT NULL
             ORDER BY rowid",
        )?
        .query_map(params![song_id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(paths.into_iter().find(exists).or(preferred))
}

fn dir_patterns(dir: &str) -> (&str, String, i64) {
    let dir = dir.trim_end_matches(std::path::MAIN_SEPARATOR);
    let prefix = format!("{dir}{}", std::path::MAIN_SEPARATOR);
    let len = prefix.chars().count() as i64;
    (dir, prefix, len)
}

pub(super) fn fetch_songs_by_ids(
    conn: &rusqlite::Connection,
    ids: &[Cuid],
) -> Result<Vec<SongListItem>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = (1..=ids.len())
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        "SELECT s.id, s.title,
                (SELECT GROUP_CONCAT(name, ', ') FROM (SELECT ar.name FROM songs_artists sa JOIN artists ar ON sa.artist_id = ar.id WHERE sa.song_id = s.id ORDER BY sa.position)) AS artist_name,
                al.title AS album_title,
                s.album_id, s.duration, s.image_id,
                (SELECT GROUP_CONCAT(g.name, ', ') FROM songs_genres sg JOIN genres g ON sg.genre_id = g.id WHERE sg.song_id = s.id) AS genres
         FROM songs s
         LEFT JOIN albums al ON s.album_id = al.id
         WHERE s.id IN ({placeholders})"
    );
    let params: Vec<&dyn ToSql> = ids.iter().map(|id| id as &dyn ToSql).collect();
    let mut stmt = conn.prepare(&sql)?;
    let map: HashMap<Cuid, SongListItem> = stmt
        .query_map(params.as_slice(), SongListItem::from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .map(|item| (item.id.clone(), item))
        .collect();
    Ok(ids.iter().filter_map(|id| map.get(id).cloned()).collect())
}

pub(super) fn song_order(sort: SongSort, ascending: bool) -> &'static str {
    match sort {
        SongSort::Title => {
            if ascending {
                "s.title COLLATE NOCASE ASC, s.id ASC"
            } else {
                "s.title COLLATE NOCASE DESC, s.id ASC"
            }
        }
        SongSort::Album => {
            if ascending {
                "COALESCE(al.title, '') COLLATE NOCASE ASC, s.id ASC"
            } else {
                "COALESCE(al.title, '') COLLATE NOCASE DESC, s.id ASC"
            }
        }
        SongSort::Duration => {
            if ascending {
                "s.duration ASC, s.id ASC"
            } else {
                "s.duration DESC, s.id ASC"
            }
        }
        SongSort::Genre => {
            if ascending {
                "genres COLLATE NOCASE ASC, s.id ASC"
            } else {
                "genres COLLATE NOCASE DESC, s.id ASC"
            }
        }

        SongSort::Default => "s.date_added DESC, s.rowid DESC",
    }
}

#[cfg(test)]
mod tests {

    use crate::db::test_util::*;
    use crate::db::{BatchTrack, ScanCache};
    use crate::models::{Cuid, SongSort};

    #[test]
    fn default_song_order_breaks_same_second_ties_by_insertion_order() {
        let (db, path) = named_db("song_recency");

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
                BatchTrack {
                    audio_hash: "3",
                    ..track("/music/3.flac", false)
                },
            ],
            &mut ScanCache::default(),
        )
        .unwrap();

        let songs = db.get_songs(None, SongSort::Default, false, 0, 10).unwrap();
        let ids: Vec<Cuid> = songs.into_iter().map(|s| s.id).collect();
        assert_eq!(
            ids,
            [
                song_id_for(&db, "/music/3.flac"),
                song_id_for(&db, "/music/2.flac"),
                song_id_for(&db, "/music/1.flac"),
            ]
        );
        cleanup(&path);
    }
}
