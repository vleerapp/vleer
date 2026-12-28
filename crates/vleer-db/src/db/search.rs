use super::Database;
use super::sources::{normalize, normalize_code, release_name, title_letters};
use crate::{
    models::{CatalogKey, Cuid, ItemKind, SearchResultRow},
    search::{
        AlbumSearchEntry, ArtistSearchEntry, PlaylistSearchEntry, SearchIndex, SongSearchEntry,
    },
};
use anyhow::Result;
use std::collections::HashMap;

impl Database {
    pub fn search(&self, query: &str, limit: i64) -> Result<Vec<SearchResultRow>> {
        let query = query.trim();
        if query.is_empty() || limit <= 0 {
            return Ok(Vec::new());
        }
        let index = self.search_index.lock();
        Ok(index.fuzzy_search_all(query, limit as usize))
    }

    pub fn count_search_matches(&self, query: &str) -> Result<(usize, usize, usize, usize, usize)> {
        let query = query.trim();
        if query.is_empty() {
            return Ok((0, 0, 0, 0, 0));
        }
        let genres = self.get_genres(query)?.len();
        let index = self.search_index.lock();
        Ok((
            index.fuzzy_song_ids(query).len(),
            index.fuzzy_album_ids(query).len(),
            index.fuzzy_artist_ids(query).len(),
            genres,
            index.fuzzy_playlist_ids(query).len(),
        ))
    }

    pub fn library_matches(&self, keys: &[CatalogKey<'_>]) -> Result<Vec<Option<Cuid>>> {
        let wanted = |kind| keys.iter().any(|key| key.kind == kind);
        let conn = self.match_conn.lock();
        let load = |kind, sql| -> Result<Named> {
            let mut named = Named {
                kind,
                entries: HashMap::new(),
                by_title: HashMap::new(),
                by_isrc: HashMap::new(),
            };
            if !wanted(kind) {
                return Ok(named);
            }
            let mut stmt = conn.prepare(sql)?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                named.add(
                    row.get(0)?,
                    &row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                );
            }
            Ok(named)
        };
        let songs = load(
            ItemKind::Song,
            "SELECT s.id, s.title, s.isrc, ar.name FROM songs s
             LEFT JOIN songs_artists sa ON sa.song_id = s.id
             LEFT JOIN artists ar ON ar.id = sa.artist_id
             ORDER BY s.id, sa.position",
        )?;
        let albums = load(
            ItemKind::Album,
            "SELECT al.id, al.title, NULL, ar.name FROM albums al
             LEFT JOIN albums_artists aa ON aa.album_id = al.id
             LEFT JOIN artists ar ON ar.id = aa.artist_id
             ORDER BY al.id, aa.position",
        )?;
        let artists = load(ItemKind::Artist, "SELECT id, name, NULL, NULL FROM artists")?;
        let playlists = load(
            ItemKind::Playlist,
            "SELECT id, name, NULL, NULL FROM playlists",
        )?;

        Ok(keys
            .iter()
            .map(|key| match key.kind {
                ItemKind::Song => songs.find(key, true),
                ItemKind::Album => albums.find(key, true),
                ItemKind::Artist => artists.find(key, false),
                ItemKind::Playlist => playlists.find(key, false),
            })
            .collect())
    }

    pub fn rebuild_search_index(&self) {
        match self.load_search_index() {
            Ok(index) => *self.search_index.lock() = index,
            Err(e) => tracing::error!("rebuild_search_index failed: {e}"),
        }
        self.rebuild_origins();
        let _ = self.index_conn.lock().release_memory();
    }

    pub(super) fn load_search_index(&self) -> Result<SearchIndex> {
        let conn = self.index_conn.lock();

        let songs = {
            let mut stmt = conn.prepare(
                "SELECT s.id, s.title,
                        COALESCE((SELECT GROUP_CONCAT(name, ', ')
                                  FROM (SELECT ar.name FROM songs_artists sa
                                        JOIN artists ar ON sa.artist_id = ar.id
                                        WHERE sa.song_id = s.id ORDER BY sa.position)), '') AS artist,
                        COALESCE(al.title, '') AS album,
                        s.image_id
                 FROM songs s
                 LEFT JOIN albums al ON s.album_id = al.id",
            )?;
            stmt.query_map([], |row| {
                Ok((
                    row.get::<_, Cuid>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .map(|(id, title, artist, album, image_id)| {
                SongSearchEntry::new(id, title, artist, album, image_id)
            })
            .collect()
        };

        let artists = {
            let mut stmt = conn.prepare("SELECT id, name, image_id FROM artists")?;
            stmt.query_map([], |row| {
                Ok(ArtistSearchEntry {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    image_id: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };

        let albums = {
            let mut stmt = conn.prepare(
                "SELECT al.id, al.title,
                        COALESCE((SELECT GROUP_CONCAT(name, ', ')
                                  FROM (SELECT ar.name FROM albums_artists aa
                                        JOIN artists ar ON aa.artist_id = ar.id
                                        WHERE aa.album_id = al.id ORDER BY aa.position)), '') AS artist,
                        al.image_id
                 FROM albums al",
            )?;
            stmt.query_map([], |row| {
                Ok((
                    row.get::<_, Cuid>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .map(|(id, title, artist, image_id)| AlbumSearchEntry::new(id, title, artist, image_id))
            .collect()
        };

        let playlists = {
            let mut stmt = conn.prepare("SELECT id, name, image_id FROM playlists")?;
            stmt.query_map([], |row| {
                Ok(PlaylistSearchEntry {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    image_id: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };

        Ok(SearchIndex {
            songs,
            artists,
            albums,
            playlists,
        })
    }
}

struct Entry {
    isrc: Option<String>,
    artists: Vec<String>,
}

fn match_key(kind: ItemKind, title: &str) -> String {
    match kind {
        ItemKind::Song => title_letters(title),
        ItemKind::Album => title_letters(&release_name(title)),
        ItemKind::Artist | ItemKind::Playlist => normalize(title),
    }
}

struct Named {
    kind: ItemKind,
    entries: HashMap<Cuid, Entry>,
    by_title: HashMap<String, Vec<Cuid>>,
    by_isrc: HashMap<String, Cuid>,
}

impl Named {
    fn add(&mut self, id: Cuid, title: &str, isrc: Option<String>, artist: Option<String>) {
        let artist = artist.as_deref().map(normalize);
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.artists.extend(artist);
            return;
        }
        let isrc = isrc.as_deref().and_then(normalize_code);
        if let Some(isrc) = &isrc {
            self.by_isrc.insert(isrc.clone(), id.clone());
        }
        self.by_title
            .entry(match_key(self.kind, title))
            .or_default()
            .push(id.clone());
        self.entries.insert(
            id,
            Entry {
                isrc,
                artists: artist.into_iter().collect(),
            },
        );
    }

    fn find(&self, key: &CatalogKey<'_>, by_artist: bool) -> Option<Cuid> {
        let isrc = key.isrc.and_then(normalize_code);
        if let Some(id) = isrc.as_ref().and_then(|isrc| self.by_isrc.get(isrc)) {
            return Some(id.clone());
        }
        let artist = normalize(key.artist);
        self.by_title
            .get(&match_key(self.kind, key.title))?
            .iter()
            .find(|id| {
                let entry = &self.entries[*id];

                (isrc.is_none() || entry.isrc.is_none())
                    && (!by_artist || same_artist(&entry.artists, &artist))
            })
            .cloned()
    }
}

fn same_artist(library: &[String], catalog: &str) -> bool {
    catalog
        .split([',', '&'])
        .map(str::trim)
        .chain([catalog])
        .any(|name| library.iter().any(|artist| artist == name))
        || (!library.is_empty() && library.join(", ") == catalog)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_util::*;
    use crate::models::RemoteSong;

    #[test]
    fn catalog_entries_are_found_by_isrc_or_by_title_and_artist() {
        let (db, path) = named_db("library_matches");
        let server = Cuid::new();
        db.add_apple_server(&server, "Apple Music", None).unwrap();
        let song = |id: &str, title: &str, isrc: Option<&str>| RemoteSong {
            id: id.to_string(),
            title: title.to_string(),
            album: Some("Paper Boats".into()),
            artists: vec!["Nia Vale".into()],
            duration: 200_000,
            isrc: isrc.map(str::to_string),
            ..Default::default()
        };
        let songs = [
            song("1", "Harbor", Some("XXAAA2400001")),
            song("2", "Lantern", None),
        ];
        db.apply_server_listing(&server, &songs, true, None, None)
            .unwrap();

        let key = |title, artist, isrc| CatalogKey {
            kind: ItemKind::Song,
            title,
            artist,
            isrc,
        };
        let found = db
            .library_matches(&[
                key("Renamed", "Somebody", Some("xx-aaa-24-00001")),
                key("harbor", "Nia Vale", None),
                key("Harbor", "Nia Vale", Some("XXAAA2400009")),
                key("Lantern", "Nia Vale & Band", Some("XXAAA2400002")),
                key("Lantern", "Somebody", None),
                CatalogKey {
                    kind: ItemKind::Artist,
                    title: "nia  vale",
                    artist: "",
                    isrc: None,
                },
                CatalogKey {
                    kind: ItemKind::Album,
                    title: "Paper Boats",
                    artist: "Nia Vale",
                    isrc: None,
                },
            ])
            .unwrap();

        let found: Vec<bool> = found.iter().map(Option::is_some).collect();
        assert_eq!(found, [true, true, false, true, false, true, true]);
        drop(db);
        cleanup(&path);
    }
}
