use super::metadata::insert_artist_alias;
use super::scan::{artist_id_cached, genre_id_cached, merge_songs, upsert_album_cached};
use super::{Database, ScanCache};
use crate::models::{
    Cuid, Origin, PendingDownload, RemoteChoice, RemoteSong, ScrobbleRoute, Server, ServerEntry,
    ServerKind, ServerRemoval, SourceState, SourceTag, SyncStats, UnmatchedSong,
};
use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::collections::{HashMap, HashSet};

const DURATION_TOLERANCE_MS: i32 = 2_000;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct PlaylistPlan {
    pub pull_add: Vec<String>,
    pub pull_remove: Vec<String>,
    pub push_add: Vec<String>,
    pub push_remove: Vec<String>,
}

fn multiset_minus(from: &[String], taking: &[String]) -> Vec<String> {
    let mut remaining: HashMap<&str, usize> = HashMap::new();
    for item in taking {
        *remaining.entry(item).or_default() += 1;
    }
    from.iter()
        .filter(|item| match remaining.get_mut(item.as_str()) {
            Some(count) if *count > 0 => {
                *count -= 1;
                false
            }
            _ => true,
        })
        .cloned()
        .collect()
}

pub fn plan_playlist(
    base: &[String],
    remote: &[String],
    local: &[String],
    known: &HashSet<String>,
) -> PlaylistPlan {
    let remote_added = multiset_minus(remote, base);
    let remote_removed = multiset_minus(base, remote);
    let local_added = multiset_minus(local, base);
    let base_known: Vec<String> = base
        .iter()
        .filter(|item| known.contains(*item))
        .cloned()
        .collect();
    let local_removed = multiset_minus(&base_known, local);
    PlaylistPlan {
        pull_add: multiset_minus(&remote_added, &local_added),
        push_add: multiset_minus(&local_added, &remote_added),
        pull_remove: multiset_minus(&remote_removed, &local_removed),
        push_remove: multiset_minus(&local_removed, &remote_removed),
    }
}

pub type FavoriteLink = (Cuid, String, Cuid, bool, Option<bool>);

#[derive(Debug, PartialEq, Eq)]
pub struct FavoriteAction {
    pub local: bool,
    pub push: Option<bool>,
    pub base: bool,
}

pub fn plan_favorite(base: Option<bool>, local: bool, server: bool) -> FavoriteAction {
    match base {
        None => {
            let merged = local || server;
            FavoriteAction {
                local: merged,
                push: (merged && !server).then_some(true),
                base: merged,
            }
        }
        Some(base) => match (server != base, local != base) {
            (true, false) => FavoriteAction {
                local: server,
                push: None,
                base: server,
            },
            (false, true) => FavoriteAction {
                local,
                push: Some(local),
                base: local,
            },
            (true, true) => FavoriteAction {
                local: local || server,
                push: (local && !server).then_some(true),
                base: local || server,
            },
            (false, false) => FavoriteAction {
                local,
                push: None,
                base,
            },
        },
    }
}

#[derive(Default)]
pub struct ServerSongMap {
    pub remote_to_local: HashMap<String, Cuid>,
    pub local_to_remote: HashMap<Cuid, Vec<String>>,
}

#[derive(Debug, Clone, Default)]
struct Identity {
    title: String,
    album: String,
    artists: Vec<String>,
    track_number: Option<i32>,
    disc_number: Option<i32>,
    duration: i32,
    mbid: Option<String>,
    isrc: Option<String>,
    hashes: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tier {
    Audio,
    Tags,
}

pub(super) fn normalize(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn normalized_set<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut set: Vec<String> = values
        .into_iter()
        .map(normalize)
        .filter(|value| !value.is_empty())
        .collect();
    set.sort_unstable();
    set.dedup();
    set
}

pub(super) fn normalize_code(value: &str) -> Option<String> {
    let code: String = value
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    (!code.is_empty()).then_some(code)
}

fn differs<T: PartialEq>(a: &Option<T>, b: &Option<T>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a != b)
}

impl Identity {
    fn of_remote(song: &RemoteSong) -> Self {
        Self {
            title: normalize(&song.title),
            album: song.album.as_deref().map(normalize).unwrap_or_default(),
            artists: normalized_set(song.artists.iter().map(String::as_str)),
            track_number: song.track_number,
            disc_number: song.disc_number,
            duration: song.duration,
            mbid: song.mbid.as_deref().and_then(normalize_code),
            isrc: song.isrc.as_deref().and_then(normalize_code),
            hashes: song.audio_hash.iter().cloned().collect(),
        }
    }

    fn compatible(&self, other: &Self) -> bool {
        self.album == other.album
            && self.duration > 0
            && other.duration > 0
            && (self.duration - other.duration).abs() <= DURATION_TOLERANCE_MS
            && !differs(&self.track_number, &other.track_number)
            && !differs(&self.disc_number, &other.disc_number)
            && !differs(&self.mbid, &other.mbid)
            && !differs(&self.isrc, &other.isrc)
    }

    fn same_tags(&self, other: &Self) -> bool {
        !self.title.is_empty()
            && !self.artists.is_empty()
            && self.title == other.title
            && self.artists == other.artists
    }
}

const LOOSE_DURATION_MS: i32 = 3_000;

fn loose_twin(index: &MatchIndex, wanted: &Identity) -> Option<Cuid> {
    if wanted.title.is_empty() || wanted.duration <= 0 {
        return None;
    }
    let fits: Vec<&Cuid> = index
        .by_title
        .get(&wanted.title)?
        .iter()
        .filter(|id| {
            index.songs.get(*id).is_some_and(|candidate| {
                candidate.duration > 0
                    && (wanted.duration - candidate.duration).abs() <= LOOSE_DURATION_MS
                    && !differs(&wanted.mbid, &candidate.mbid)
                    && !differs(&wanted.isrc, &candidate.isrc)
                    && ((!wanted.album.is_empty() && wanted.album == candidate.album)
                        || wanted
                            .artists
                            .iter()
                            .any(|artist| candidate.artists.contains(artist)))
            })
        })
        .collect();
    match fits.as_slice() {
        [only] => Some((*only).clone()),
        many => {
            let same_place: Vec<&&Cuid> = many
                .iter()
                .filter(|id| {
                    index.songs.get(**id).is_some_and(|candidate| {
                        candidate.album == wanted.album
                            && candidate.track_number.is_some()
                            && candidate.track_number == wanted.track_number
                    })
                })
                .collect();
            match same_place.as_slice() {
                [only] => Some((***only).clone()),
                _ => None,
            }
        }
    }
}

#[derive(Default)]
struct MatchIndex {
    songs: HashMap<Cuid, Identity>,
    by_mbid: HashMap<String, Vec<Cuid>>,
    by_isrc: HashMap<String, Vec<Cuid>>,
    by_title: HashMap<String, Vec<Cuid>>,
    by_hash: HashMap<String, Vec<Cuid>>,
}

impl MatchIndex {
    fn load(conn: &Connection, filter: &str) -> Result<Self> {
        let mut artists: HashMap<Cuid, Vec<String>> = HashMap::new();
        let mut stmt = conn.prepare(
            "SELECT sa.song_id, ar.name FROM songs_artists sa
             JOIN artists ar ON ar.id = sa.artist_id",
        )?;
        for row in stmt.query_map([], |row| {
            Ok((row.get::<_, Cuid>(0)?, row.get::<_, String>(1)?))
        })? {
            let (id, name) = row?;
            artists.entry(id).or_default().push(name);
        }

        let mut hashes: HashMap<Cuid, Vec<String>> = HashMap::new();
        let mut stmt = conn.prepare(
            "SELECT local_id, audio_hash FROM sources
             WHERE kind = 'song' AND audio_hash IS NOT NULL",
        )?;
        for row in stmt.query_map([], |row| {
            Ok((row.get::<_, Cuid>(0)?, row.get::<_, String>(1)?))
        })? {
            let (id, hash) = row?;
            hashes.entry(id).or_default().push(hash);
        }

        let mut index = Self::default();
        let mut stmt = conn.prepare(&format!(
            "SELECT s.id, s.title, COALESCE(al.title, ''), s.track_number, s.disc_number,
                    s.duration, s.mbid, s.isrc
             FROM songs s LEFT JOIN albums al ON al.id = s.album_id
             WHERE {filter}"
        ))?;
        for row in stmt.query_map([], |row| {
            Ok((
                row.get::<_, Cuid>(0)?,
                Identity {
                    title: normalize(&row.get::<_, String>(1)?),
                    album: normalize(&row.get::<_, String>(2)?),
                    artists: Vec::new(),
                    track_number: row.get(3)?,
                    disc_number: row.get(4)?,
                    duration: row.get(5)?,
                    mbid: row
                        .get::<_, Option<String>>(6)?
                        .as_deref()
                        .and_then(normalize_code),
                    isrc: row
                        .get::<_, Option<String>>(7)?
                        .as_deref()
                        .and_then(normalize_code),
                    hashes: Vec::new(),
                },
            ))
        })? {
            let (id, mut identity) = row?;
            if let Some(names) = artists.get(&id) {
                identity.artists = normalized_set(names.iter().map(String::as_str));
            }
            identity.hashes = hashes.remove(&id).unwrap_or_default();
            index.insert(id, identity);
        }
        Ok(index)
    }

    fn insert(&mut self, id: Cuid, identity: Identity) {
        for hash in &identity.hashes {
            self.by_hash
                .entry(hash.clone())
                .or_default()
                .push(id.clone());
        }
        if let Some(mbid) = &identity.mbid {
            self.by_mbid
                .entry(mbid.clone())
                .or_default()
                .push(id.clone());
        }
        if let Some(isrc) = &identity.isrc {
            self.by_isrc
                .entry(isrc.clone())
                .or_default()
                .push(id.clone());
        }
        self.by_title
            .entry(identity.title.clone())
            .or_default()
            .push(id.clone());
        self.songs.insert(id, identity);
    }

    fn audio_hits(&self, wanted: &Identity) -> Vec<Cuid> {
        let hits: HashSet<&Cuid> = wanted
            .hashes
            .iter()
            .filter_map(|hash| self.by_hash.get(hash))
            .flatten()
            .collect();
        let mut hits: Vec<Cuid> = hits.into_iter().cloned().collect();
        hits.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        hits
    }

    fn find(&self, wanted: &Identity) -> Option<(Cuid, Tier)> {
        let hits = self.audio_hits(wanted);
        match hits.as_slice() {
            [] => self.find_by_tags(wanted, None).map(|id| (id, Tier::Tags)),
            [only] => Some((only.clone(), Tier::Audio)),
            many => {
                let same_album: Vec<&Cuid> = many
                    .iter()
                    .filter(|id| {
                        self.songs
                            .get(*id)
                            .is_some_and(|song| song.album == wanted.album)
                    })
                    .collect();
                match same_album.as_slice() {
                    [only] => Some(((*only).clone(), Tier::Audio)),
                    _ => self
                        .find_by_tags(wanted, Some(many))
                        .map(|id| (id, Tier::Tags)),
                }
            }
        }
    }

    fn find_by_tags(&self, wanted: &Identity, among: Option<&[Cuid]>) -> Option<Cuid> {
        let tiers: [(Option<&Vec<Cuid>>, bool); 3] = [
            (
                wanted.mbid.as_ref().and_then(|key| self.by_mbid.get(key)),
                false,
            ),
            (
                wanted.isrc.as_ref().and_then(|key| self.by_isrc.get(key)),
                false,
            ),
            (self.by_title.get(&wanted.title), true),
        ];
        for (candidates, needs_same_tags) in tiers {
            let hits: HashSet<&Cuid> = candidates
                .into_iter()
                .flatten()
                .filter(|id| among.is_none_or(|among| among.contains(id)))
                .filter(|id| {
                    self.songs.get(*id).is_some_and(|candidate| {
                        wanted.compatible(candidate)
                            && (!needs_same_tags || wanted.same_tags(candidate))
                    })
                })
                .collect();
            if !hits.is_empty() {
                return (hits.len() == 1)
                    .then(|| hits.into_iter().next().cloned())
                    .flatten();
            }
        }
        None
    }
}

const CREDIT_SEPARATORS: [&str; 7] = [" & ", ", ", " x ", " feat. ", " ft. ", " vs. ", " \u{b7} "];

fn without_features(title: &str) -> String {
    let mut out = title.to_string();
    for open in ["(feat.", "[feat.", "(ft.", "[ft."] {
        while let Some(start) = out.find(open) {
            let close = if open.starts_with('(') { ')' } else { ']' };
            let end = out[start..]
                .find(close)
                .map_or(out.len(), |end| start + end + 1);
            out.replace_range(start..end, "");
        }
    }
    if let Some(start) = out.find(" feat. ") {
        out.truncate(start);
    }
    normalize(&out)
}

pub fn release_name(album: &str) -> String {
    let album = without_features(album);
    [" - single", " - ep", " ep"]
        .iter()
        .find_map(|suffix| album.strip_suffix(suffix))
        .map_or_else(|| album.clone(), str::to_string)
}

fn credits(artists: &[String]) -> HashSet<String> {
    let mut names: Vec<String> = artists.to_vec();
    for separator in CREDIT_SEPARATORS {
        names = names
            .iter()
            .flat_map(|name| name.split(separator))
            .map(normalize)
            .filter(|name| !name.is_empty())
            .collect();
    }
    names.into_iter().collect()
}

pub fn title_letters(title: &str) -> String {
    without_features(title)
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CopyFit {
    other_release: bool,
    other_track: bool,
    other_recording: bool,
}

fn copy_fit(copy: &Identity, other: &Identity) -> Option<CopyFit> {
    let timed = copy.duration > 0
        && other.duration > 0
        && (copy.duration - other.duration).abs() <= DURATION_TOLERANCE_MS;
    if !timed || differs(&copy.mbid, &other.mbid) || differs(&copy.isrc, &other.isrc) {
        return None;
    }
    let (ours, theirs) = (credits(&copy.artists), credits(&other.artists));
    if ours.is_empty() || theirs.is_empty() {
        return None;
    }
    let other_recording = copy.isrc.is_none() || copy.isrc != other.isrc;
    let other_release =
        copy.album.is_empty() || release_name(&copy.album) != release_name(&other.album);
    let other_track = copy.track_number != other.track_number;
    let same_recording = !other_recording
        && (!ours.is_disjoint(&theirs)
            || title_letters(&copy.title) == title_letters(&other.title));
    let same_release = !other_release
        && without_features(&copy.title) == without_features(&other.title)
        && !differs(&copy.track_number, &other.track_number)
        && !differs(&copy.disc_number, &other.disc_number)
        && (ours.is_subset(&theirs) || theirs.is_subset(&ours));
    (same_recording || same_release).then_some(CopyFit {
        other_release,
        other_track,
        other_recording,
    })
}

fn merge_apple_copies(conn: &Transaction<'_>) -> Result<usize> {
    const APPLE: &str = "src.server_id IN (SELECT id FROM servers WHERE kind = 'apple')";
    let copies = MatchIndex::load(
        conn,
        &format!(
            "EXISTS (SELECT 1 FROM sources src WHERE src.kind = 'song' AND src.local_id = s.id
                     AND {APPLE})
             AND NOT EXISTS (SELECT 1 FROM sources src WHERE src.kind = 'song'
                     AND src.local_id = s.id
                     AND (src.manual OR src.server_id IS NULL OR NOT {APPLE}))"
        ),
    )?;
    if copies.songs.is_empty() {
        return Ok(0);
    }
    let others = MatchIndex::load(
        conn,
        &format!(
            "EXISTS (SELECT 1 FROM sources src WHERE src.kind = 'song' AND src.local_id = s.id)
             AND NOT EXISTS (SELECT 1 FROM sources src WHERE src.kind = 'song'
                     AND src.local_id = s.id AND {APPLE})"
        ),
    )?;
    let mut by_title: HashMap<String, Vec<&Cuid>> = HashMap::new();
    for (id, song) in &others.songs {
        by_title
            .entry(without_features(&song.title))
            .or_default()
            .push(id);
    }

    let mut pairs: Vec<(CopyFit, &Cuid, &Cuid)> = Vec::new();
    for (copy_id, copy) in &copies.songs {
        let by_code = copy.isrc.as_ref().and_then(|isrc| others.by_isrc.get(isrc));
        let candidates: HashSet<&Cuid> = by_title
            .get(&without_features(&copy.title))
            .into_iter()
            .flatten()
            .copied()
            .chain(by_code.into_iter().flatten())
            .collect();
        let mut fits: Vec<(CopyFit, &Cuid)> = candidates
            .into_iter()
            .filter_map(|id| Some((copy_fit(copy, &others.songs[id])?, id)))
            .collect();
        fits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.as_str().cmp(b.1.as_str())));
        let unsure = fits
            .first()
            .zip(fits.get(1))
            .is_some_and(|(best, next)| best.0 == next.0 && best.0.other_recording);
        if !unsure {
            pairs.extend(fits.into_iter().map(|(fit, id)| (fit, copy_id, id)));
        }
    }
    pairs.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.as_str().cmp(b.1.as_str()))
            .then_with(|| a.2.as_str().cmp(b.2.as_str()))
    });

    let mut merged = 0;
    let mut cache = ScanCache::default();
    let (mut moved, mut taken) = (HashSet::new(), HashSet::new());
    for (_, copy, target) in pairs {
        if !moved.contains(copy) && !taken.contains(target) {
            let details = Details::of_song(conn, copy)?;
            merge_songs(conn, copy, target)?;
            overlay_song(conn, &mut cache, target, &details)?;
            moved.insert(copy);
            taken.insert(target);
            merged += 1;
        }
    }
    Ok(merged)
}

struct Placement {
    source: Option<Cuid>,
    song_id: Option<Cuid>,
    tier: Option<Tier>,
    forced_new: bool,
}

fn write_playlist_base(conn: &Connection, source_id: &Cuid, base: &[String]) -> Result<()> {
    conn.execute(
        "DELETE FROM playlist_sync_entries WHERE source_id = ?1",
        params![source_id],
    )?;
    for (position, remote) in base.iter().enumerate() {
        conn.execute(
            "INSERT INTO playlist_sync_entries (source_id, position, remote_song_id)
             VALUES (?1, ?2, ?3)",
            params![source_id, position as i64, remote],
        )?;
    }
    Ok(())
}

fn existing_sources(conn: &Connection, server_id: &Cuid) -> Result<HashMap<String, (Cuid, Cuid)>> {
    let mut stmt = conn.prepare(
        "SELECT remote_id, id, local_id FROM sources WHERE server_id = ?1 AND kind = 'song'",
    )?;
    let rows = stmt
        .query_map(params![server_id], |row| {
            Ok((row.get(0)?, (row.get(1)?, row.get(2)?)))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

fn album_of(conn: &Connection, song_id: &Cuid) -> Result<Option<Cuid>> {
    Ok(conn
        .prepare_cached("SELECT album_id FROM songs WHERE id = ?1")?
        .query_row(params![song_id], |row| row.get(0))
        .optional()?
        .flatten())
}

fn owns_metadata(conn: &Connection, song_id: &Cuid, source_id: &Cuid) -> Result<bool> {
    let best: Option<Cuid> = conn
        .prepare_cached(
            "SELECT src.id FROM sources src LEFT JOIN servers sv ON sv.id = src.server_id
             WHERE src.kind = 'song' AND src.local_id = ?1
             ORDER BY sv.kind IS NOT 'apple', src.server_id IS NOT NULL, sv.priority, sv.id, src.rowid
             LIMIT 1",
        )?
        .query_row(params![song_id], |row| row.get(0))
        .optional()?;
    Ok(best.as_ref() == Some(source_id))
}

pub(super) fn apple_song(conn: &Connection, song_id: &Cuid) -> Result<bool> {
    Ok(conn
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM sources src JOIN servers sv ON sv.id = src.server_id
             WHERE src.kind = 'song' AND src.local_id = ?1 AND sv.kind = 'apple')",
        )?
        .query_row(params![song_id], |row| row.get(0))?)
}

pub(super) fn apple_artist(conn: &Connection, artist_id: &Cuid) -> Result<bool> {
    Ok(conn
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM songs_artists sa
             JOIN sources src ON src.kind = 'song' AND src.local_id = sa.song_id
             JOIN servers sv ON sv.id = src.server_id
             WHERE sa.artist_id = ?1 AND sv.kind = 'apple')",
        )?
        .query_row(params![artist_id], |row| row.get(0))?)
}

fn held_elsewhere(conn: &Connection, song_id: &Cuid) -> Result<bool> {
    Ok(conn
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM sources src LEFT JOIN servers sv ON sv.id = src.server_id
             WHERE src.kind = 'song' AND src.local_id = ?1 AND sv.kind IS NOT 'apple')",
        )?
        .query_row(params![song_id], |row| row.get(0))?)
}

#[derive(Default)]
struct Details {
    title: String,
    date: Option<String>,
    isrc: Option<String>,
    artists: Vec<String>,
    genres: Vec<String>,
}

impl Details {
    fn of_remote(song: &RemoteSong) -> Self {
        Self {
            title: song.title.clone(),
            date: song.year.map(|year| year.to_string()),
            isrc: song.isrc.clone(),
            artists: song.artists.clone(),
            genres: song.genres.clone(),
        }
    }

    fn of_song(conn: &Connection, song_id: &Cuid) -> Result<Self> {
        let names = |sql| -> Result<Vec<String>> {
            Ok(conn
                .prepare_cached(sql)?
                .query_map(params![song_id], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        };
        let (title, date, isrc) = conn
            .prepare_cached("SELECT title, date, isrc FROM songs WHERE id = ?1")?
            .query_row(params![song_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
        Ok(Self {
            title,
            date,
            isrc,
            artists: names(
                "SELECT ar.name FROM songs_artists sa JOIN artists ar ON ar.id = sa.artist_id
                 WHERE sa.song_id = ?1 ORDER BY sa.position",
            )?,
            genres: names(
                "SELECT g.name FROM songs_genres sg JOIN genres g ON g.id = sg.genre_id
                 WHERE sg.song_id = ?1",
            )?,
        })
    }
}

fn respell_artists(
    tx: &Transaction<'_>,
    cache: &mut ScanCache,
    song_id: &Cuid,
    names: &[String],
) -> Result<()> {
    let linked: Vec<(Cuid, String)> = tx
        .prepare_cached(
            "SELECT ar.id, ar.name FROM songs_artists sa JOIN artists ar ON ar.id = sa.artist_id
             WHERE sa.song_id = ?1",
        )?
        .query_map(params![song_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for name in names {
        let same = linked
            .iter()
            .find(|(_, old)| old != name && title_letters(old) == title_letters(name));
        let Some((artist_id, old)) = same else {
            continue;
        };
        let renamed = tx
            .prepare_cached("UPDATE OR IGNORE artists SET name = ?2 WHERE id = ?1")?
            .execute(params![artist_id, name])?;
        if renamed > 0 {
            insert_artist_alias(tx, old, artist_id, name)?;
            cache.artists.clear();
        }
    }
    Ok(())
}

fn overlay_song(
    tx: &Transaction<'_>,
    cache: &mut ScanCache,
    song_id: &Cuid,
    details: &Details,
) -> Result<()> {
    tx.prepare_cached(
        "UPDATE songs SET
            title = COALESCE(NULLIF(?2, ''), title),
            date = COALESCE(?3, date),
            isrc = COALESCE(?4, isrc)
         WHERE id = ?1",
    )?
    .execute(params![song_id, details.title, details.date, details.isrc])?;
    if !details.artists.is_empty() && !joins_credits(tx, song_id, &details.artists)? {
        respell_artists(tx, cache, song_id, &details.artists)?;
        let artists: Vec<&str> = details.artists.iter().map(String::as_str).collect();
        credit_artists(tx, cache, song_id, &artists)?;
    }
    if !details.genres.is_empty() {
        tag_genres(tx, cache, song_id, &details.genres)?;
    }
    Ok(())
}

fn joins_credits(conn: &Connection, song_id: &Cuid, artists: &[String]) -> Result<bool> {
    let [joined] = artists else {
        return Ok(false);
    };
    let current: Vec<String> = conn
        .prepare_cached(
            "SELECT ar.name FROM songs_artists sa JOIN artists ar ON ar.id = sa.artist_id
             WHERE sa.song_id = ?1",
        )?
        .query_map(params![song_id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let joined = normalize(joined);
    Ok(current.len() > 1 && current.iter().all(|name| joined.contains(&normalize(name))))
}

fn joined_parts<'a>(name: &str, known: &'a HashMap<String, String>) -> Option<Vec<&'a str>> {
    let parts: Vec<&str> = name
        .split(", ")
        .flat_map(|part| part.split(" & "))
        .map(|part| known.get(&normalize(part)).map(String::as_str))
        .collect::<Option<_>>()?;
    (parts.len() > 1).then_some(parts)
}

fn split_joined_songs(tx: &Transaction<'_>, cache: &mut ScanCache) -> Result<usize> {
    let known: HashMap<String, String> = tx
        .prepare("SELECT name FROM artists")?
        .query_map([], |row| row.get::<_, String>(0))?
        .map(|name| name.map(|name| (normalize(&name), name)))
        .collect::<rusqlite::Result<_>>()?;
    let songs: Vec<(Cuid, Cuid, String)> = tx
        .prepare(
            "SELECT sa.song_id, ar.id, ar.name FROM songs_artists sa
             JOIN artists ar ON ar.id = sa.artist_id
             WHERE (ar.name LIKE '% & %' OR ar.name LIKE '%, %')
               AND EXISTS (SELECT 1 FROM sources src JOIN servers sv ON sv.id = src.server_id
                   WHERE src.kind = 'song' AND src.local_id = sa.song_id AND sv.kind = 'apple')",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut split = 0;
    for (song, combined, name) in songs {
        let Some(parts) = joined_parts(&name, &known) else {
            continue;
        };
        let current: Vec<(Cuid, String)> = tx
            .prepare_cached(
                "SELECT ar.id, ar.name FROM songs_artists sa JOIN artists ar ON ar.id = sa.artist_id
                 WHERE sa.song_id = ?1 ORDER BY sa.position",
            )?
            .query_map(params![song], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let credits: Vec<&str> = current
            .iter()
            .flat_map(|(id, name)| {
                if *id == combined {
                    parts.clone()
                } else {
                    vec![name.as_str()]
                }
            })
            .collect();
        credit_artists(tx, cache, &song, &credits)?;
        split += 1;
    }
    Ok(split)
}

fn split_joined_albums(tx: &Transaction<'_>) -> Result<usize> {
    let joined: Vec<(Cuid, Cuid, String)> = tx
        .prepare(
            "SELECT aa.album_id, ar.id, ar.name FROM albums_artists aa
             JOIN artists ar ON ar.id = aa.artist_id
             WHERE ar.name LIKE '% & %'
               AND NOT EXISTS (SELECT 1 FROM songs_artists sa WHERE sa.artist_id = ar.id)
               AND EXISTS (SELECT 1 FROM songs s
                   JOIN sources src ON src.kind = 'song' AND src.local_id = s.id
                   JOIN servers sv ON sv.id = src.server_id
                   WHERE s.album_id = aa.album_id AND sv.kind = 'apple')",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut split = 0;
    for (album, combined, name) in joined {
        let credited: Vec<(String, Cuid)> = tx
            .prepare_cached(
                "SELECT ar.name, ar.id FROM songs s
                 JOIN songs_artists sa ON sa.song_id = s.id
                 JOIN artists ar ON ar.id = sa.artist_id
                 WHERE s.album_id = ?1",
            )?
            .query_map(params![album], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let known: HashMap<String, String> = credited
            .iter()
            .map(|(name, _)| (normalize(name), name.clone()))
            .collect();
        let Some(parts) = joined_parts(&name, &known) else {
            continue;
        };
        let position: i64 = tx.query_row(
            "SELECT position FROM albums_artists WHERE album_id = ?1 AND artist_id = ?2",
            params![album, combined],
            |row| row.get(0),
        )?;
        let ids = parts
            .iter()
            .filter_map(|part| credited.iter().find(|(name, _)| name == part));
        for (offset, (_, artist)) in (0i64..).zip(ids) {
            tx.execute(
                "INSERT INTO albums_artists (album_id, artist_id, position) VALUES (?1, ?2, ?3)
                 ON CONFLICT(album_id, artist_id) DO UPDATE SET position = excluded.position",
                params![album, artist, position + offset],
            )?;
        }
        tx.execute(
            "DELETE FROM albums_artists WHERE album_id = ?1 AND artist_id = ?2",
            params![album, combined],
        )?;
        split += 1;
    }
    Ok(split)
}

fn credit_artists(
    tx: &Transaction<'_>,
    cache: &mut ScanCache,
    song_id: &Cuid,
    artists: &[&str],
) -> Result<()> {
    let linked: Vec<Cuid> = tx
        .prepare_cached("SELECT artist_id FROM songs_artists WHERE song_id = ?1")?
        .query_map(params![song_id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut credited: Vec<Cuid> = Vec::new();
    for name in artists {
        let artist_id = artist_id_cached(tx, cache, name)?;
        if !credited.contains(&artist_id) {
            tx.prepare_cached(
                "INSERT INTO songs_artists (song_id, artist_id, position) VALUES (?1, ?2, ?3)
                 ON CONFLICT(song_id, artist_id) DO UPDATE SET position = excluded.position",
            )?
            .execute(params![song_id, artist_id, credited.len() as i64])?;
            credited.push(artist_id);
        }
    }
    for artist_id in linked.iter().filter(|id| !credited.contains(id)) {
        tx.prepare_cached("DELETE FROM songs_artists WHERE song_id = ?1 AND artist_id = ?2")?
            .execute(params![song_id, artist_id])?;
        let dropped = tx
            .prepare_cached(
                "DELETE FROM artists WHERE id = ?1
                   AND COALESCE(favorite, 0) = 0 AND COALESCE(pinned, 0) = 0
                   AND NOT EXISTS (SELECT 1 FROM songs_artists WHERE artist_id = ?1)
                   AND NOT EXISTS (SELECT 1 FROM albums_artists WHERE artist_id = ?1)",
            )?
            .execute(params![artist_id])?;
        if dropped > 0 {
            cache.artists.clear();
        }
    }
    Ok(())
}

fn tag_genres(
    tx: &Transaction<'_>,
    cache: &mut ScanCache,
    song_id: &Cuid,
    genres: &[String],
) -> Result<()> {
    tx.prepare_cached("DELETE FROM songs_genres WHERE song_id = ?1")?
        .execute(params![song_id])?;
    for name in genres {
        let genre_id = genre_id_cached(tx, cache, name)?;
        tx.prepare_cached(
            "INSERT OR IGNORE INTO songs_genres (song_id, genre_id) VALUES (?1, ?2)",
        )?
        .execute(params![song_id, genre_id])?;
    }
    Ok(())
}

fn album_votes(
    conn: &Connection,
    songs: &[RemoteSong],
    placements: &[Placement],
) -> Result<HashMap<String, Cuid>> {
    let mut votes: HashMap<&str, HashMap<Cuid, usize>> = HashMap::new();
    for (song, placement) in songs.iter().zip(placements) {
        let (Some(remote_album), Some(song_id)) = (&song.album_id, &placement.song_id) else {
            continue;
        };
        if let Some(album) = album_of(conn, song_id)? {
            *votes
                .entry(remote_album)
                .or_default()
                .entry(album)
                .or_default() += 1;
        }
    }
    Ok(votes
        .into_iter()
        .filter_map(|(remote_album, counts)| {
            counts
                .into_iter()
                .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.as_str().cmp(a.0.as_str())))
                .map(|(album, _)| (remote_album.to_string(), album))
        })
        .collect())
}

fn write_remote_song(
    tx: &Transaction<'_>,
    cache: &mut ScanCache,
    song_id: &Cuid,
    song: &RemoteSong,
    voted_album: Option<&Cuid>,
) -> Result<()> {
    let artists: Vec<&str> = song.artists.iter().map(String::as_str).collect();
    let current = album_of(tx, song_id)?;
    let same_title = |album: &Cuid| -> Result<bool> {
        let title: Option<String> = tx
            .prepare_cached("SELECT title FROM albums WHERE id = ?1")?
            .query_row(params![album], |row| row.get(0))
            .optional()?;
        Ok(title.as_deref().map(normalize) == song.album.as_deref().map(normalize))
    };
    let album_id = match song.album.as_deref() {
        None => None,
        Some(title) => match voted_album.or(current.as_ref()) {
            Some(album) if same_title(album)? => Some(album.clone()),
            _ => Some(upsert_album_cached(
                tx,
                cache,
                title,
                song.album_artist.as_deref(),
                &artists,
            )?),
        },
    };

    tx.prepare_cached(
        "INSERT INTO songs (id, title, album_id, date, duration, track_number, disc_number, isrc, mbid, image_checked, date_added, lufs)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, COALESCE(DATETIME(?10), DATETIME('now')), ?11)
         ON CONFLICT(id) DO UPDATE SET
            lufs = COALESCE(excluded.lufs, songs.lufs),
            title = excluded.title,
            album_id = excluded.album_id,
            date = COALESCE(excluded.date, songs.date),
            duration = excluded.duration,
            track_number = COALESCE(excluded.track_number, songs.track_number),
            disc_number = COALESCE(excluded.disc_number, songs.disc_number),
            isrc = COALESCE(excluded.isrc, songs.isrc),
            mbid = COALESCE(excluded.mbid, songs.mbid)",
    )?
    .execute(params![
        song_id,
        song.title,
        album_id,
        song.year.map(|year| year.to_string()),
        song.duration,
        song.track_number,
        song.disc_number,
        song.isrc,
        song.mbid,
        song.created,
        song.lufs
    ])?;

    credit_artists(tx, cache, song_id, &artists)?;
    tag_genres(tx, cache, song_id, &song.genres)
}

fn delete_if_unused(conn: &Connection, song_id: &Cuid) -> Result<usize> {
    Ok(conn
        .prepare_cached(
            "DELETE FROM songs WHERE id = ?1
               AND COALESCE(favorite, 0) = 0 AND COALESCE(pinned, 0) = 0
               AND NOT EXISTS (SELECT 1 FROM sources WHERE kind = 'song' AND local_id = ?1)
               AND NOT EXISTS (SELECT 1 FROM playlist_songs WHERE song_id = ?1)",
        )?
        .execute(params![song_id])?)
}

#[derive(Clone, Copy, Default)]
struct SongOrigin {
    local: bool,
    downloaded: bool,
    servers: u64,
}

#[derive(Clone, Copy, Default)]
struct Tally {
    songs: u32,
    local: u32,
    downloaded: u32,
    streamed: u32,
    unavailable: u32,
    has_local_files: bool,
    servers: u64,
}

impl Tally {
    fn add(&mut self, song: SongOrigin) {
        self.songs += 1;
        self.has_local_files |= song.local;
        self.servers |= song.servers;
        if song.local {
            self.local += 1;
        } else if song.downloaded {
            self.downloaded += 1;
        } else if song.servers != 0 {
            self.streamed += 1;
        } else {
            self.unavailable += 1;
        }
    }
}

#[derive(Default)]
pub(super) struct OriginIndex {
    servers: Vec<SourceTag>,
    server_ids: Vec<Cuid>,
    songs: HashMap<Cuid, SongOrigin>,
    albums: HashMap<Cuid, Tally>,
    artists: HashMap<Cuid, Tally>,
    playlists: HashMap<Cuid, Tally>,
    playlist_hosts: HashMap<Cuid, u64>,
    any_local: bool,
}

impl OriginIndex {
    fn tags(&self, mask: u64) -> Vec<SourceTag> {
        self.servers
            .iter()
            .enumerate()
            .filter(|(index, _)| mask & (1u64 << index.min(&63)) != 0)
            .map(|(_, tag)| tag.clone())
            .collect()
    }

    fn origin(&self, tally: Tally) -> Origin {
        let state = if tally.unavailable == tally.songs && tally.songs > 0 {
            SourceState::Unavailable
        } else if tally.streamed > 0 {
            SourceState::Remote
        } else {
            SourceState::OnDevice
        };
        let servers = self.tags(tally.servers);
        Origin {
            state,
            songs: tally.songs,
            local: tally.local,
            downloaded: tally.downloaded,
            streamed: tally.streamed,
            unavailable: tally.unavailable,
            has_local_files: tally.has_local_files,
            servers,
            servers_exist: !self.servers.is_empty(),
            hosts: None,
        }
    }

    fn song(&self, id: &Cuid) -> SongOrigin {
        self.songs.get(id).copied().unwrap_or_default()
    }

    fn tally<'a>(&self, songs: impl IntoIterator<Item = &'a Cuid>) -> Tally {
        let mut tally = Tally::default();
        for id in songs {
            tally.add(self.song(id));
        }
        tally
    }
}

fn load_origins(conn: &Connection) -> Result<OriginIndex> {
    let mut index = OriginIndex::default();
    let mut server_slots: HashMap<Cuid, usize> = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT id, name, kind FROM servers WHERE config_state != 2 ORDER BY priority, id",
    )?;
    let mut servers = Vec::new();
    for row in stmt.query_map([], |row| {
        Ok((
            row.get::<_, Cuid>(0)?,
            row.get::<_, String>(1)?,
            server_kind(row, 2)?,
        ))
    })? {
        let (id, name, kind) = row?;
        server_slots.insert(id.clone(), servers.len());
        index.server_ids.push(id);
        servers.push((name, kind));
    }
    index.servers = SourceTag::distinct(&servers);

    let apple_slot = index
        .servers
        .iter()
        .position(|tag| tag.kind == ServerKind::Apple);
    let mut stmt = conn.prepare(
        "SELECT local_id, server_id, path IS NOT NULL, download_file IS NOT NULL,
             apple_id IS NOT NULL
         FROM sources WHERE kind = 'song'",
    )?;
    for row in stmt.query_map([], |row| {
        Ok((
            row.get::<_, Cuid>(0)?,
            row.get::<_, Option<Cuid>>(1)?,
            row.get::<_, bool>(2)?,
            row.get::<_, bool>(3)?,
            row.get::<_, bool>(4)?,
        ))
    })? {
        let (song, server, has_path, has_download, on_apple) = row?;
        let origin = index.songs.entry(song).or_default();
        if on_apple && let Some(slot) = apple_slot {
            origin.servers |= 1u64 << slot.min(63);
        }
        match server {
            None => origin.local |= has_path,
            Some(server) => {
                origin.downloaded |= has_download;
                if let Some(slot) = server_slots.get(&server) {
                    origin.servers |= 1u64 << (*slot).min(63);
                }
            }
        }
    }

    let mut stmt = conn.prepare("SELECT id, album_id FROM songs")?;
    let all: Vec<(Cuid, Option<Cuid>)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (song, album) in &all {
        let origin = index.song(song);
        if let Some(album) = album {
            index.albums.entry(album.clone()).or_default().add(origin);
        }
    }
    let mut stmt = conn.prepare("SELECT song_id, artist_id FROM songs_artists")?;
    for row in stmt.query_map([], |row| {
        Ok((row.get::<_, Cuid>(0)?, row.get::<_, Cuid>(1)?))
    })? {
        let (song, artist) = row?;
        let origin = index.song(&song);
        index.artists.entry(artist).or_default().add(origin);
    }
    let mut stmt = conn.prepare("SELECT playlist_id, song_id FROM playlist_songs")?;
    for row in stmt.query_map([], |row| {
        Ok((row.get::<_, Cuid>(0)?, row.get::<_, Cuid>(1)?))
    })? {
        let (playlist, song) = row?;
        let origin = index.song(&song);
        index.playlists.entry(playlist).or_default().add(origin);
    }
    let mut stmt = conn.prepare(
        "SELECT local_id, server_id FROM sources
         WHERE kind = 'playlist' AND server_id IS NOT NULL AND local_id IS NOT NULL
             AND local_id != ''",
    )?;
    for row in stmt.query_map([], |row| {
        Ok((row.get::<_, Cuid>(0)?, row.get::<_, Cuid>(1)?))
    })? {
        let (playlist, server) = row?;
        if let Some(slot) = server_slots.get(&server) {
            *index.playlist_hosts.entry(playlist).or_default() |= 1u64 << (*slot).min(63);
        }
    }
    index.any_local = index.songs.values().any(|song| song.local);
    Ok(index)
}

impl Database {
    pub(super) fn rebuild_origins(&self) {
        use std::sync::atomic::Ordering;
        for _ in 0..4 {
            let generation = self.origin_generation.load(Ordering::Acquire);
            let loaded = {
                let conn = self.index_conn.lock();
                load_origins(&conn)
            };
            match loaded {
                Ok(index) => {
                    let mut slot = self.origins.write();
                    if self.origin_generation.load(Ordering::Acquire) == generation {
                        *slot = index;
                        return;
                    }
                }
                Err(e) => {
                    tracing::error!("rebuild_origins failed: {e}");
                    return;
                }
            }
        }
    }

    pub(super) fn refresh_playlist_origin(&self, playlist_id: &Cuid) {
        let songs: Result<Vec<Cuid>> = (|| {
            let conn = self.conn.lock();
            let mut stmt =
                conn.prepare_cached("SELECT song_id FROM playlist_songs WHERE playlist_id = ?1")?;
            Ok(stmt
                .query_map(params![playlist_id], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        })();
        let hosts: Result<Vec<Cuid>> = (|| {
            let conn = self.conn.lock();
            let mut stmt = conn.prepare_cached(
                "SELECT server_id FROM sources
                 WHERE kind = 'playlist' AND local_id = ?1 AND server_id IS NOT NULL",
            )?;
            Ok(stmt
                .query_map(params![playlist_id], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        })();
        let mut index = self.origins.write();
        match (songs, hosts) {
            (Ok(songs), Ok(hosts)) => {
                let tally = index.tally(songs.iter());
                index.playlists.insert(playlist_id.clone(), tally);
                let mask = hosts
                    .iter()
                    .filter_map(|host| index.server_ids.iter().position(|id| id == host))
                    .fold(0u64, |mask, slot| mask | 1u64 << slot.min(63));
                index.playlist_hosts.insert(playlist_id.clone(), mask);
            }
            (Err(e), _) | (_, Err(e)) => tracing::error!("refresh_playlist_origin failed: {e}"),
        }
        self.origin_generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    pub fn has_servers(&self) -> bool {
        !self.origins.read().servers.is_empty()
    }

    pub fn song_origin(&self, id: &Cuid) -> Origin {
        if self.held.read().contains_key(id)
            && let Some(tag) = self.apple_tag()
        {
            return Origin::remote(tag);
        }
        let index = self.origins.read();
        index.origin(index.tally([id]))
    }

    pub fn album_origin(&self, id: &Cuid) -> Origin {
        let index = self.origins.read();
        index.origin(index.albums.get(id).copied().unwrap_or_default())
    }

    pub fn artist_origin(&self, id: &Cuid) -> Origin {
        let index = self.origins.read();
        index.origin(index.artists.get(id).copied().unwrap_or_default())
    }

    pub fn playlist_origin(&self, id: &Cuid) -> Origin {
        let index = self.origins.read();
        let mut origin = index.origin(index.playlists.get(id).copied().unwrap_or_default());
        let hosts = index.playlist_hosts.get(id).copied().unwrap_or(0);
        origin.hosts = Some(index.tags(hosts));
        origin
    }

    pub fn source_tags(&self) -> Vec<SourceTag> {
        self.origins.read().servers.clone()
    }

    pub fn source_tag(&self, name: &str, kind: ServerKind) -> SourceTag {
        self.origins
            .read()
            .servers
            .iter()
            .find(|tag| tag.name == name)
            .cloned()
            .unwrap_or_else(|| SourceTag::new(name, kind))
    }

    pub fn apple_tag(&self) -> Option<SourceTag> {
        self.origins
            .read()
            .servers
            .iter()
            .find(|tag| tag.kind == ServerKind::Apple)
            .cloned()
    }

    pub fn has_local_songs(&self) -> bool {
        self.origins.read().any_local
    }

    pub fn unmatched_apple_songs(&self) -> Result<Vec<UnmatchedSong>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT s.id, s.isrc, s.album_id, MAX(src.apple_checked) = 1
             FROM songs s
             JOIN sources src ON src.kind = 'song' AND src.local_id = s.id
             LEFT JOIN servers sv ON sv.id = src.server_id
             GROUP BY s.id
             HAVING MAX(src.apple_checked) < 2 AND MAX(sv.kind IS 'apple') = 0
             ORDER BY s.album_id, s.id",
        )?;
        Ok(stmt
            .query_map([], |row| {
                Ok(UnmatchedSong {
                    id: row.get(0)?,
                    isrc: row.get(1)?,
                    album_id: row.get(2)?,
                    tried: row.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn store_apple_matches(
        &self,
        matches: &[(Cuid, Option<String>)],
        complete: bool,
    ) -> Result<()> {
        let checked = if complete { 2 } else { 1 };
        let changed = {
            let mut conn = self.conn.lock();
            let tx = conn.transaction()?;
            let mut changed = 0;
            {
                let mut stmt = tx.prepare_cached(
                    "UPDATE sources SET
                         apple_id = COALESCE(apple_id, ?2),
                         apple_checked = MAX(apple_checked, ?3)
                     WHERE kind = 'song' AND local_id = ?1
                         AND ((apple_id IS NULL AND ?2 IS NOT NULL) OR apple_checked < ?3)",
                )?;
                for (song, catalog_id) in matches {
                    let rows = stmt.execute(params![song, catalog_id, checked])?;
                    if catalog_id.is_some() {
                        changed += rows;
                    }
                }
            }
            tx.commit()?;
            changed
        };
        if changed > 0 {
            self.rebuild_origins();
        }
        Ok(())
    }

    pub fn apple_match(&self, song_id: &Cuid) -> Result<Option<String>> {
        Ok(self
            .conn
            .lock()
            .prepare_cached(
                "SELECT apple_id FROM sources
                 WHERE kind = 'song' AND local_id = ?1 AND apple_id IS NOT NULL LIMIT 1",
            )?
            .query_row(params![song_id], |row| row.get(0))
            .optional()?)
    }
}

const SERVER_SELECT: &str = "SELECT sv.id, sv.name, sv.url, sv.username, sv.auth, sv.priority,
        sv.sync_marker, sv.last_synced,
        (SELECT COUNT(DISTINCT src.local_id) FROM sources src
         WHERE src.server_id = sv.id AND src.kind = 'song') AS song_count,
        sv.scrobbles, sv.kind
     FROM servers sv";

const APPLE_URL: &str = "https://music.apple.com";

fn server_kind(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<ServerKind> {
    let value: String = row.get(column)?;
    Ok(ServerKind::parse(&value).unwrap_or(ServerKind::Subsonic))
}

fn server_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Server> {
    Ok(Server {
        id: row.get(0)?,
        name: row.get(1)?,
        url: row.get(2)?,
        username: row.get(3)?,
        auth: row.get(4)?,
        priority: row.get(5)?,
        sync_marker: row.get(6)?,
        last_synced: row.get(7)?,
        song_count: row.get(8)?,
        scrobbles: row.get(9)?,
        kind: server_kind(row, 10)?,
    })
}

impl Database {
    pub fn get_servers(&self) -> Result<Vec<Server>> {
        let conn = self.conn.lock();
        super::collect_mapped(
            &conn,
            &format!("{SERVER_SELECT} WHERE sv.config_state != 2 ORDER BY sv.priority, sv.id"),
            [],
            server_from_row,
        )
    }

    pub fn add_server(
        &self,
        id: &Cuid,
        name: &str,
        url: &str,
        username: Option<&str>,
        auth: &str,
    ) -> Result<()> {
        self.conn.lock().execute(
            "INSERT INTO servers (id, name, url, username, auth, priority)
             VALUES (?1, ?2, ?3, ?4, ?5, (SELECT COALESCE(MAX(priority), -1) + 1 FROM servers))
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, url = excluded.url,
                 username = excluded.username, auth = excluded.auth, sync_marker = '',
                 config_state = 0",
            params![id, name, url, username, auth],
        )?;
        self.rebuild_origins();
        Ok(())
    }

    pub fn set_server_username(&self, id: &Cuid, username: Option<&str>) -> Result<()> {
        self.conn.lock().execute(
            "UPDATE servers SET username = ?2 WHERE id = ?1",
            params![id, username],
        )?;
        Ok(())
    }

    pub fn add_apple_server(&self, id: &Cuid, name: &str, username: Option<&str>) -> Result<()> {
        self.conn.lock().execute(
            "INSERT INTO servers (id, name, url, username, auth, priority, kind)
             VALUES (?1, ?2, ?3, ?4, 'token',
                     (SELECT COALESCE(MAX(priority), -1) + 1 FROM servers), ?5)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, url = excluded.url,
                 username = excluded.username, auth = excluded.auth, kind = excluded.kind,
                 sync_marker = '', config_state = 0",
            params![id, name, APPLE_URL, username, ServerKind::Apple.as_str()],
        )?;
        self.rebuild_origins();
        Ok(())
    }

    pub fn offline_server_id(&self, url: &str, username: Option<&str>) -> Result<Option<Cuid>> {
        Ok(self
            .conn
            .lock()
            .query_row(
                "SELECT id FROM servers
                 WHERE config_state = 2 AND url = ?1 AND username IS ?2 LIMIT 1",
                params![url, username],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn apply_server_entries(&self, entries: &[ServerEntry]) -> Result<()> {
        {
            let mut conn = self.conn.lock();
            let tx = conn.transaction()?;
            let known: Vec<(Cuid, String, Option<String>)> = tx
                .prepare("SELECT id, url, username FROM servers WHERE kind != 'apple'")?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut used: HashSet<Cuid> = HashSet::new();
            for (priority, entry) in entries.iter().enumerate() {
                let id = known
                    .iter()
                    .find(|(id, url, username)| {
                        !used.contains(id) && *url == entry.url && *username == entry.username
                    })
                    .map_or_else(Cuid::new, |(id, ..)| id.clone());
                let auth = match entry.auth.as_str() {
                    "apikey" => "apikey",
                    "password" => "password",
                    _ => "token",
                };
                tx.execute(
                    "INSERT INTO servers (id, name, url, username, auth, priority,
                                          scrobbles, config_state)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1)
                     ON CONFLICT (id) DO UPDATE SET
                         sync_marker = CASE WHEN url IS NOT excluded.url
                             OR username IS NOT excluded.username
                             OR auth IS NOT excluded.auth THEN '' ELSE sync_marker END,
                         name = excluded.name, url = excluded.url,
                         username = excluded.username, auth = excluded.auth,
                         priority = excluded.priority,
                         scrobbles = excluded.scrobbles,
                         config_state = 1",
                    params![
                        id,
                        entry.name,
                        entry.url,
                        entry.username,
                        auth,
                        priority as i64,
                        entry.scrobbles
                    ],
                )?;
                used.insert(id);
            }
            let written: Vec<Cuid> = tx
                .prepare("SELECT id FROM servers WHERE config_state = 1 AND kind != 'apple'")?
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for id in written.iter().filter(|id| !used.contains(id)) {
                tx.execute(
                    "UPDATE servers SET config_state = 2 WHERE id = ?1",
                    params![id],
                )?;
                tx.execute(
                    "UPDATE sources SET download_requested = 0 WHERE server_id = ?1",
                    params![id],
                )?;
            }
            tx.commit()?;
        }
        self.rebuild_origins();
        Ok(())
    }

    pub fn server_entries(&self) -> Result<Vec<ServerEntry>> {
        Ok(self
            .get_servers()?
            .into_iter()
            .filter(|server| server.kind != ServerKind::Apple)
            .map(|server| ServerEntry {
                name: server.name,
                url: server.url,
                username: server.username,
                auth: server.auth,
                scrobbles: server.scrobbles,
            })
            .collect())
    }

    pub fn mark_servers_written(&self) -> Result<()> {
        self.conn.lock().execute(
            "UPDATE servers SET config_state = 1 WHERE config_state = 0",
            [],
        )?;
        Ok(())
    }

    pub fn update_server(
        &self,
        id: &Cuid,
        name: &str,
        username: Option<&str>,
        auth: &str,
    ) -> Result<()> {
        let changed = self.conn.lock().execute(
            "UPDATE servers SET name = ?2, username = ?3, auth = ?4, sync_marker = ''
             WHERE id = ?1",
            params![id, name, username, auth],
        )?;
        anyhow::ensure!(changed == 1, "this server was removed");
        self.conn.lock().execute(
            "UPDATE sources SET synced_favorite = NULL WHERE server_id = ?1",
            params![id],
        )?;
        self.rebuild_origins();
        Ok(())
    }

    pub fn rename_server(&self, id: &Cuid, name: &str) -> Result<()> {
        let changed = self.conn.lock().execute(
            "UPDATE servers SET name = ?2 WHERE id = ?1",
            params![id, name],
        )?;
        anyhow::ensure!(changed == 1, "this server was removed");
        self.rebuild_origins();
        Ok(())
    }

    pub fn request_downloads(&self, songs: &[Cuid], allow_apple: bool) -> Result<usize> {
        let mut requested = 0;
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        for song in songs {
            requested += tx.execute(
                "UPDATE sources SET download_requested = 1
                 WHERE id = (SELECT src.id FROM sources src
                             JOIN servers sv ON sv.id = src.server_id AND sv.config_state != 2
                             WHERE src.kind = 'song' AND src.local_id = ?1
                               AND (?2 OR sv.kind != 'apple')
                             ORDER BY sv.kind = 'apple', sv.priority, sv.id, src.rowid LIMIT 1)
                   AND download_file IS NULL AND download_requested != 1
                   AND NOT EXISTS (SELECT 1 FROM sources local WHERE local.kind = 'song'
                                     AND local.local_id = ?1 AND local.server_id IS NULL)
                   AND NOT EXISTS (SELECT 1 FROM sources done WHERE done.kind = 'song'
                                     AND done.local_id = ?1 AND done.download_file IS NOT NULL)",
                params![song, allow_apple],
            )?;
        }
        tx.commit()?;
        Ok(requested)
    }

    pub fn downloadable_songs(&self, songs: &[Cuid], allow_apple: bool) -> Result<HashSet<Cuid>> {
        let streamed: Vec<&Cuid> = songs
            .iter()
            .filter(|song| self.song_origin(song).streamed > 0)
            .collect();
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT 1 FROM sources src
             JOIN servers sv ON sv.id = src.server_id AND sv.config_state != 2
             WHERE src.kind = 'song' AND src.local_id = ?1 AND (?2 OR sv.kind != 'apple')",
        )?;
        let mut downloadable = HashSet::new();
        for song in streamed {
            if stmt.exists(params![song, allow_apple])? {
                downloadable.insert(song.clone());
            }
        }
        Ok(downloadable)
    }

    pub fn pending_downloads(&self) -> Result<Vec<PendingDownload>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT src.id, src.local_id, sv.id, sv.name, sv.url, sv.username, sv.auth, sv.priority,
                    src.remote_id, src.format, src.bitrate, src.size, sv.kind
             FROM sources src JOIN servers sv ON sv.id = src.server_id AND sv.config_state != 2
             WHERE src.kind = 'song' AND src.download_requested = 1 AND src.download_file IS NULL
             ORDER BY src.rowid",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(PendingDownload {
                    source_id: row.get(0)?,
                    song_id: row.get(1)?,
                    size: row.get(11)?,
                    choice: RemoteChoice {
                        server: Server {
                            id: row.get(2)?,
                            name: row.get(3)?,
                            url: row.get(4)?,
                            username: row.get(5)?,
                            auth: row.get(6)?,
                            priority: row.get(7)?,
                            sync_marker: None,
                            last_synced: None,
                            song_count: 0,
                            scrobbles: false,
                            kind: server_kind(row, 12)?,
                        },
                        remote_id: row.get(8)?,
                        format: row.get(9)?,
                        bitrate: row.get(10)?,
                    },
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn mark_downloaded(&self, song_id: &Cuid) {
        let containing = (|| -> Result<[Vec<Cuid>; 3]> {
            let conn = self.conn.lock();
            let ids = |sql: &str| -> Result<Vec<Cuid>> {
                Ok(conn
                    .prepare_cached(sql)?
                    .query_map(params![song_id], |row| row.get(0))?
                    .collect::<rusqlite::Result<_>>()?)
            };
            Ok([
                ids("SELECT album_id FROM songs WHERE id = ?1 AND album_id IS NOT NULL")?,
                ids("SELECT artist_id FROM songs_artists WHERE song_id = ?1")?,
                ids("SELECT playlist_id FROM playlist_songs WHERE song_id = ?1")?,
            ])
        })();
        let [albums, artists, playlists] = match containing {
            Ok(containing) => containing,
            Err(e) => {
                tracing::error!("mark_downloaded failed: {e}");
                return;
            }
        };
        let mut guard = self.origins.write();
        let index = &mut *guard;
        let Some(song) = index.songs.get_mut(song_id) else {
            return;
        };
        if std::mem::replace(&mut song.downloaded, true) || song.local {
            return;
        }
        for (tallies, ids) in [
            (&mut index.albums, albums),
            (&mut index.artists, artists),
            (&mut index.playlists, playlists),
        ] {
            for id in ids {
                if let Some(tally) = tallies.get_mut(&id) {
                    tally.streamed = tally.streamed.saturating_sub(1);
                    tally.downloaded += 1;
                }
            }
        }
        self.origin_generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    pub fn finish_download(
        &self,
        source_id: &Cuid,
        file: &str,
        bitrate: Option<i32>,
    ) -> Result<bool> {
        let changed = self.conn.lock().execute(
            "UPDATE sources SET download_file = ?2, download_bitrate = ?3
             WHERE id = ?1 AND download_requested = 1",
            params![source_id, file, bitrate],
        )?;
        Ok(changed == 1)
    }

    pub fn cancel_download_request(&self, source_id: &Cuid) -> Result<()> {
        self.conn.lock().execute(
            "UPDATE sources SET download_requested = 2 WHERE id = ?1 AND download_requested = 1",
            params![source_id],
        )?;
        Ok(())
    }

    pub fn is_download_requested(&self, source_id: &Cuid) -> bool {
        self.conn
            .lock()
            .query_row(
                "SELECT download_requested = 1 FROM sources WHERE id = ?1",
                params![source_id],
                |row| row.get(0),
            )
            .unwrap_or(false)
    }

    pub fn download_batch(&self) -> Result<(u32, u32)> {
        Ok(self.conn.lock().query_row(
            "SELECT COUNT(*) FILTER (WHERE download_file IS NOT NULL OR download_requested = 2),
                    COUNT(*)
             FROM sources WHERE kind = 'song' AND download_requested != 0",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    pub fn end_download_batch(&self) -> Result<()> {
        self.conn.lock().execute(
            "UPDATE sources SET download_requested = 0
             WHERE download_requested != 0
               AND NOT EXISTS (SELECT 1 FROM sources WHERE kind = 'song'
                                 AND download_requested = 1 AND download_file IS NULL)",
            [],
        )?;
        Ok(())
    }

    pub fn remove_song_downloads(&self, songs: &[Cuid]) -> Result<Vec<String>> {
        let mut files = Vec::new();
        {
            let mut conn = self.conn.lock();
            let tx = conn.transaction()?;
            for song in songs {
                let removed: Vec<String> = tx
                    .prepare_cached(
                        "SELECT download_file FROM sources
                         WHERE kind = 'song' AND local_id = ?1 AND download_file IS NOT NULL",
                    )?
                    .query_map(params![song], |row| row.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                files.extend(removed);
                tx.execute(
                    "UPDATE sources SET download_requested = 0, download_bitrate = NULL,
                            download_file = NULL
                     WHERE kind = 'song' AND local_id = ?1",
                    params![song],
                )?;
            }
            tx.commit()?;
        }
        self.rebuild_origins();
        Ok(files)
    }

    pub fn remove_all_downloads(&self) -> Result<Vec<String>> {
        let files = self.referenced_download_files()?.into_iter().collect();
        self.conn.lock().execute(
            "UPDATE sources SET download_requested = 0, download_bitrate = NULL, download_file = NULL
             WHERE download_file IS NOT NULL OR download_requested != 0",
            [],
        )?;
        self.rebuild_origins();
        Ok(files)
    }

    pub fn downloaded_file(&self, song_id: &Cuid) -> Result<Option<String>> {
        Ok(self
            .conn
            .lock()
            .query_row(
                "SELECT download_file FROM sources
                 WHERE kind = 'song' AND local_id = ?1 AND download_file IS NOT NULL
                 ORDER BY rowid LIMIT 1",
                params![song_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn local_audio_format(&self, path: &str) -> Result<Option<(Option<String>, Option<i32>)>> {
        Ok(self
            .conn
            .lock()
            .query_row(
                "SELECT format, bitrate FROM sources WHERE kind = 'song' AND path = ?1 LIMIT 1",
                params![path],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    pub fn downloaded_audio_format(
        &self,
        file: &str,
    ) -> Result<Option<(Option<String>, Option<i32>)>> {
        Ok(self
            .conn
            .lock()
            .query_row(
                "SELECT format, COALESCE(download_bitrate, bitrate) FROM sources
                 WHERE download_file = ?1 LIMIT 1",
                params![file],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    pub fn referenced_download_files(&self) -> Result<HashSet<String>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare_cached("SELECT download_file FROM sources WHERE download_file IS NOT NULL")?;
        let rows = stmt
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn download_files_for_server(&self, server_id: &Cuid) -> Result<Vec<String>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT download_file FROM sources WHERE server_id = ?1 AND download_file IS NOT NULL",
        )?;
        let rows = stmt
            .query_map(params![server_id], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn mark_scrobble_pending(&self, song_id: &Cuid, server_id: &Cuid) -> Result<()> {
        self.conn.lock().execute(
            "UPDATE events SET scrobble_server_id = ?2
             WHERE id = (SELECT id FROM events WHERE event_type = 'PLAY' AND song_id = ?1
                         ORDER BY timestamp DESC LIMIT 1)",
            params![song_id, server_id],
        )?;
        Ok(())
    }

    pub fn pending_scrobbles(&self) -> Result<Vec<(Cuid, Cuid, String, i64)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT e.id, e.scrobble_server_id, src.remote_id,
                    CAST(STRFTIME('%s', e.timestamp) AS INTEGER) * 1000
             FROM events e
             JOIN sources src ON src.kind = 'song' AND src.local_id = e.song_id
                 AND src.server_id = e.scrobble_server_id
             WHERE e.event_type = 'PLAY' AND e.scrobble_server_id IS NOT NULL
                 AND e.scrobbled_at IS NULL
                 AND STRFTIME('%s', 'now') - STRFTIME('%s', e.timestamp) < 1209600
             ORDER BY e.timestamp",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn mark_event_scrobbled(&self, event_id: &Cuid) -> Result<()> {
        self.conn.lock().execute(
            "UPDATE events SET scrobbled_at = STRFTIME('%Y-%m-%d %H:%M:%f', 'now') WHERE id = ?1",
            params![event_id],
        )?;
        Ok(())
    }

    pub fn set_server_scrobbles(&self, id: &Cuid, scrobbles: bool) -> Result<()> {
        self.conn.lock().execute(
            "UPDATE servers SET scrobbles = ?2 WHERE id = ?1",
            params![id, scrobbles],
        )?;
        Ok(())
    }

    pub fn scrobble_route(&self, song_id: &Cuid) -> Result<Option<ScrobbleRoute>> {
        let conn = self.conn.lock();
        Ok(conn
            .query_row(
                "SELECT sv.id, sv.name, sv.url, sv.username, sv.auth, sv.priority,
                        src.remote_id, src.format, src.bitrate,
                        sv.scrobbles, sv.kind
                 FROM sources src JOIN servers sv ON sv.id = src.server_id AND sv.config_state != 2
                 WHERE src.kind = 'song' AND src.local_id = ?1
                 ORDER BY sv.kind = 'apple', sv.scrobbles DESC,
                          sv.priority, sv.id, src.rowid
                 LIMIT 1",
                params![song_id],
                |row| {
                    let scrobbles: bool = row.get(9)?;
                    Ok(ScrobbleRoute {
                        choice: RemoteChoice {
                            server: Server {
                                id: row.get(0)?,
                                name: row.get(1)?,
                                url: row.get(2)?,
                                username: row.get(3)?,
                                auth: row.get(4)?,
                                priority: row.get(5)?,
                                sync_marker: None,
                                last_synced: None,
                                song_count: 0,
                                scrobbles,
                                kind: server_kind(row, 10)?,
                            },
                            remote_id: row.get(6)?,
                            format: row.get(7)?,
                            bitrate: row.get(8)?,
                        },
                        scrobbles,
                    })
                },
            )
            .optional()?)
    }

    pub fn favorite_links(&self, server_id: &Cuid) -> Result<Vec<FavoriteLink>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT src.id, src.remote_id, s.id, COALESCE(s.favorite, 0), src.synced_favorite
             FROM sources src JOIN songs s ON s.id = src.local_id
             WHERE src.server_id = ?1 AND src.kind = 'song'",
        )?;
        let rows = stmt
            .query_map(params![server_id], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn apply_favorites(
        &self,
        local: &[(Cuid, bool, bool)],
        bases: &[(Cuid, bool)],
    ) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        for (song, favorite, seen) in local {
            tx.execute(
                "UPDATE songs SET favorite = ?2 WHERE id = ?1 AND COALESCE(favorite, 0) = ?3",
                params![song, favorite, seen],
            )?;
        }
        for (source, base) in bases {
            tx.execute(
                "UPDATE sources SET synced_favorite = ?2 WHERE id = ?1",
                params![source, base],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn remote_choices(&self, song_id: &Cuid) -> Result<Vec<RemoteChoice>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT sv.id, sv.name, sv.url, sv.username, sv.auth, sv.priority,
                    src.remote_id, src.format, src.bitrate, sv.kind
             FROM sources src JOIN servers sv ON sv.id = src.server_id AND sv.config_state != 2
             WHERE src.kind = 'song' AND src.local_id = ?1
             ORDER BY sv.kind = 'apple', sv.priority, sv.id, src.rowid",
        )?;
        let rows = stmt
            .query_map(params![song_id], |row| {
                Ok(RemoteChoice {
                    server: Server {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        url: row.get(2)?,
                        username: row.get(3)?,
                        auth: row.get(4)?,
                        priority: row.get(5)?,
                        sync_marker: None,
                        last_synced: None,
                        song_count: 0,
                        scrobbles: false,
                        kind: server_kind(row, 9)?,
                    },
                    remote_id: row.get(6)?,
                    format: row.get(7)?,
                    bitrate: row.get(8)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn server_song_map(&self, server_id: &Cuid) -> Result<ServerSongMap> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT remote_id, local_id FROM sources
             WHERE server_id = ?1 AND kind = 'song' ORDER BY rowid",
        )?;
        let mut map = ServerSongMap::default();
        for row in stmt.query_map(params![server_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Cuid>(1)?))
        })? {
            let (remote, local) = row?;
            map.local_to_remote
                .entry(local.clone())
                .or_default()
                .push(remote.clone());
            map.remote_to_local.insert(remote, local);
        }
        Ok(map)
    }

    pub fn synced_playlists(
        &self,
        server_id: &Cuid,
    ) -> Result<HashMap<String, (Cuid, Cuid, bool)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT remote_id, id, local_id, manual FROM sources
             WHERE server_id = ?1 AND kind = 'playlist'",
        )?;
        let rows = stmt
            .query_map(params![server_id], |row| {
                Ok((row.get(0)?, (row.get(1)?, row.get(2)?, row.get(3)?)))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn playlist_base(&self, source_id: &Cuid) -> Result<Vec<String>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT remote_song_id FROM playlist_sync_entries WHERE source_id = ?1 ORDER BY position",
        )?;
        let rows = stmt
            .query_map(params![source_id], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn set_playlist_base(&self, source_id: &Cuid, base: &[String]) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        write_playlist_base(&tx, source_id, base)?;
        tx.commit()?;
        Ok(())
    }

    pub fn unlink_playlist(&self, source_id: &Cuid) -> Result<()> {
        self.conn
            .lock()
            .execute("DELETE FROM sources WHERE id = ?1", params![source_id])?;
        self.rebuild_origins();
        Ok(())
    }

    pub fn playlist_server_ids(&self, playlist_id: &Cuid) -> Result<Vec<Cuid>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT server_id FROM sources
             WHERE kind = 'playlist' AND local_id = ?1 AND server_id IS NOT NULL",
        )?;
        let rows = stmt
            .query_map(params![playlist_id], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn link_playlist(
        &self,
        playlist_id: &Cuid,
        server_id: &Cuid,
        remote_id: &str,
        base: &[String],
    ) -> Result<()> {
        let source_id = Cuid::new();
        {
            let mut conn = self.conn.lock();
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO sources (id, kind, local_id, server_id, remote_id)
                 VALUES (?1, 'playlist', ?2, ?3, ?4)",
                params![source_id, playlist_id, server_id, remote_id],
            )?;
            write_playlist_base(&tx, &source_id, base)?;
            tx.commit()?;
        }
        self.refresh_playlist_origin(playlist_id);
        Ok(())
    }

    pub fn stop_syncing_playlist(&self, playlist_id: &Cuid, server_id: &Cuid) -> Result<()> {
        {
            let mut conn = self.conn.lock();
            let tx = conn.transaction()?;
            let sources: Vec<Cuid> = tx
                .prepare_cached(
                    "SELECT id FROM sources
                     WHERE kind = 'playlist' AND server_id = ?1 AND local_id = ?2",
                )?
                .query_map(params![server_id, playlist_id], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for source in &sources {
                tx.execute(
                    "UPDATE sources SET local_id = '', manual = 1 WHERE id = ?1",
                    params![source],
                )?;
                tx.execute(
                    "DELETE FROM playlist_sync_entries WHERE source_id = ?1",
                    params![source],
                )?;
            }
            tx.commit()?;
        }
        self.refresh_playlist_origin(playlist_id);
        Ok(())
    }

    pub fn playlist_songs_in_order(&self, playlist_id: &Cuid) -> Result<Vec<Cuid>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT song_id FROM playlist_songs WHERE playlist_id = ?1 ORDER BY position, rowid",
        )?;
        let rows = stmt
            .query_map(params![playlist_id], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn create_synced_playlist(
        &self,
        server_id: &Cuid,
        remote_id: &str,
        name: &str,
        songs: &[Cuid],
        base: &[String],
    ) -> Result<Cuid> {
        let playlist_id = Cuid::new();
        let source_id = Cuid::new();
        {
            let mut conn = self.conn.lock();
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO playlists (id, name) VALUES (?1, ?2)",
                params![playlist_id, name],
            )?;
            for (position, song) in songs.iter().enumerate() {
                tx.execute(
                    "INSERT INTO playlist_songs (id, playlist_id, song_id, position)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![Cuid::new(), playlist_id, song, position as i64],
                )?;
            }
            tx.execute(
                "INSERT INTO sources (id, kind, local_id, server_id, remote_id)
                 VALUES (?1, 'playlist', ?2, ?3, ?4)",
                params![source_id, playlist_id, server_id, remote_id],
            )?;
            write_playlist_base(&tx, &source_id, base)?;
            tx.commit()?;
        }
        self.upsert_playlist(&playlist_id, name, None, false)?;
        self.refresh_playlist_origin(&playlist_id);
        Ok(playlist_id)
    }

    pub fn apply_playlist_pull(
        &self,
        playlist_id: &Cuid,
        add: &[Cuid],
        remove: &[Cuid],
    ) -> Result<()> {
        {
            let mut conn = self.conn.lock();
            let tx = conn.transaction()?;
            for song in remove {
                tx.execute(
                    "DELETE FROM playlist_songs WHERE rowid = (
                         SELECT rowid FROM playlist_songs WHERE playlist_id = ?1 AND song_id = ?2
                         ORDER BY position, rowid LIMIT 1)",
                    params![playlist_id, song],
                )?;
            }
            for song in add {
                tx.execute(
                    "INSERT INTO playlist_songs (id, playlist_id, song_id, position)
                     VALUES (?1, ?2, ?3, COALESCE(
                         (SELECT MAX(position) FROM playlist_songs WHERE playlist_id = ?2), -1) + 1)",
                    params![Cuid::new(), playlist_id, song],
                )?;
            }
            tx.commit()?;
        }
        self.refresh_playlist_origin(playlist_id);
        Ok(())
    }

    pub fn source_cover_id(&self, source_id: &Cuid) -> Option<String> {
        self.conn
            .lock()
            .query_row(
                "SELECT cover_id FROM sources WHERE id = ?1",
                params![source_id],
                |row| row.get(0),
            )
            .ok()
            .flatten()
    }

    pub fn songs_needing_server_cover(&self, server_id: &Cuid) -> Result<Vec<(Cuid, String)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT s.id, src.cover_id FROM songs s
             JOIN sources src ON src.kind = 'song' AND src.local_id = s.id
                  AND src.server_id = ?1 AND src.cover_id IS NOT NULL
             JOIN servers sv ON sv.id = src.server_id
             WHERE (s.image_id IS NULL OR (sv.kind = 'apple' AND src.cover_applied IS NOT src.cover_id))
               AND (s.image_checked = 1 OR NOT EXISTS (
                        SELECT 1 FROM sources local WHERE local.kind = 'song'
                          AND local.local_id = s.id AND local.path IS NOT NULL))
               AND (sv.kind = 'apple' OR NOT EXISTS (
                        SELECT 1 FROM sources other JOIN servers o ON o.id = other.server_id
                        WHERE other.kind = 'song' AND other.local_id = s.id AND o.kind = 'apple'
                          AND other.cover_id IS NOT NULL))
             GROUP BY s.id",
        )?;
        let rows = stmt
            .query_map(params![server_id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn apply_server_cover(
        &self,
        server_id: &Cuid,
        song_id: &Cuid,
        cover_id: &str,
    ) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let apple = tx.execute(
            "UPDATE sources SET cover_applied = ?3
             WHERE kind = 'song' AND server_id = ?1 AND local_id = ?2 AND cover_id = ?3
               AND server_id IN (SELECT id FROM servers WHERE kind = 'apple')",
            params![server_id, song_id, cover_id],
        )?;
        if apple > 0 {
            tx.execute(
                "UPDATE albums SET image_id = (SELECT image_id FROM songs WHERE id = ?1)
                 WHERE id = (SELECT album_id FROM songs WHERE id = ?1)
                   AND NOT EXISTS (
                        SELECT 1 FROM songs s WHERE s.album_id = albums.id AND NOT EXISTS (
                            SELECT 1 FROM sources src JOIN servers sv ON sv.id = src.server_id
                            WHERE src.kind = 'song' AND src.local_id = s.id AND sv.kind = 'apple'))",
                params![song_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_playlist_cover_if_missing(
        &self,
        playlist_id: &Cuid,
        image_id: &str,
        data: Option<&[u8]>,
    ) -> Result<bool> {
        let mut conn = self.write_conn.lock();
        let tx = conn.transaction()?;
        if let Some(data) = data {
            tx.execute(
                "INSERT INTO images (id, data) VALUES (?1, ?2) ON CONFLICT(id) DO NOTHING",
                params![image_id, data],
            )?;
        }
        let updated = tx.execute(
            "UPDATE playlists SET image_id = ?2 WHERE id = ?1 AND image_id IS NULL",
            params![playlist_id, image_id],
        )?;
        tx.commit()?;
        Ok(updated > 0)
    }

    pub fn local_audio_fingerprints(&self) -> Result<Vec<(String, i32)>> {
        let conn = self.conn.lock();
        super::collect_mapped(
            &conn,
            "SELECT DISTINCT src.audio_hash, s.duration FROM sources src
             JOIN songs s ON s.id = src.local_id
             WHERE src.kind = 'song' AND src.server_id IS NULL AND src.audio_hash IS NOT NULL",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    }

    pub fn count_songs_only_on_server(&self, id: &Cuid) -> Result<(i64, i64)> {
        let conn = self.conn.lock();
        Ok(conn.query_row(
            "SELECT COUNT(*),
                    COALESCE(SUM(
                        COALESCE(s.favorite, 0) OR COALESCE(s.pinned, 0)
                        OR EXISTS (SELECT 1 FROM playlist_songs p WHERE p.song_id = s.id)
                    ), 0)
             FROM songs s
             WHERE EXISTS (SELECT 1 FROM sources src WHERE src.kind = 'song'
                           AND src.local_id = s.id AND src.server_id = ?1)
               AND NOT EXISTS (SELECT 1 FROM sources other WHERE other.kind = 'song'
                               AND other.local_id = s.id AND other.server_id IS NOT ?1)",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    pub fn remove_server(&self, id: &Cuid) -> Result<ServerRemoval> {
        let mut outcome = ServerRemoval::default();
        {
            let mut conn = self.write_conn.lock();
            let tx = conn.transaction()?;
            let quoted = id.as_str().replace('\'', "''");
            let held = MatchIndex::load(
                &tx,
                &format!(
                    "s.id IN (SELECT local_id FROM sources WHERE kind = 'song'
                              AND server_id = '{quoted}')
                     AND NOT EXISTS (SELECT 1 FROM sources other WHERE other.kind = 'song'
                              AND other.local_id = s.id AND other.server_id IS NOT '{quoted}')"
                ),
            )?;
            let elsewhere = MatchIndex::load(
                &tx,
                &format!(
                    "s.id IN (SELECT local_id FROM sources WHERE kind = 'song'
                              AND server_id IS NOT '{quoted}')"
                ),
            )?;
            for (song, identity) in &held.songs {
                match loose_twin(&elsewhere, identity) {
                    Some(twin) => {
                        merge_songs(&tx, song, &twin)?;
                        outcome.remapped.push((song.clone(), twin));
                    }
                    None => outcome.deleted.push(song.clone()),
                }
            }
            tx.execute("DELETE FROM servers WHERE id = ?1", params![id])?;
            for song_id in &outcome.deleted {
                outcome.removed += tx
                    .prepare_cached(
                        "DELETE FROM songs WHERE id = ?1 AND NOT EXISTS (
                             SELECT 1 FROM sources WHERE kind = 'song' AND local_id = ?1)",
                    )?
                    .execute(params![song_id])?;
            }
            tx.execute("UPDATE servers SET sync_marker = ''", [])?;
            tx.commit()?;
        }
        self.rebuild_search_index();
        Ok(outcome)
    }

    pub fn apply_server_listing(
        &self,
        server_id: &Cuid,
        songs: &[RemoteSong],
        allow_removal: bool,
        marker: Option<&str>,
        marker_before: Option<&str>,
    ) -> Result<SyncStats> {
        let mut stats = SyncStats::default();
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let present: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM servers WHERE id = ?1 AND config_state != 2)",
            params![server_id],
            |row| row.get(0),
        )?;
        if !present {
            bail!("this server was removed");
        }
        let apple: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM servers WHERE id = ?1 AND kind = 'apple')",
            params![server_id],
            |row| row.get(0),
        )?;
        let mut known = existing_sources(&tx, server_id)?;
        let mut index = MatchIndex::load(&tx, "1")?;
        let mut cache = ScanCache::default();

        let mut placements: Vec<Placement> = songs
            .iter()
            .map(|song| match known.remove(&song.id) {
                Some((source, song_id)) => Placement {
                    source: Some(source),
                    song_id: Some(song_id),
                    tier: None,
                    forced_new: false,
                },
                None => {
                    let found = index.find(&Identity::of_remote(song));
                    Placement {
                        source: None,
                        tier: found.as_ref().map(|(_, tier)| *tier),
                        song_id: found.map(|(id, _)| id),
                        forced_new: false,
                    }
                }
            })
            .collect();
        let mut audio_claims: HashMap<Cuid, Vec<usize>> = HashMap::new();
        for (position, placement) in placements.iter().enumerate() {
            if let (Some(song_id), Some(Tier::Audio), None) =
                (&placement.song_id, placement.tier, &placement.source)
            {
                audio_claims
                    .entry(song_id.clone())
                    .or_default()
                    .push(position);
            }
        }
        for (target, claimants) in audio_claims {
            if claimants.len() < 2 {
                continue;
            }
            let album = index.songs.get(&target).map(|song| song.album.clone());
            let on_album: Vec<usize> = claimants
                .iter()
                .copied()
                .filter(|position| {
                    Some(&Identity::of_remote(&songs[*position]).album) == album.as_ref()
                })
                .collect();
            let keep = match on_album.as_slice() {
                [only] => Some(*only),
                _ => None,
            };
            for position in claimants {
                if Some(position) != keep {
                    placements[position].song_id = None;
                    placements[position].forced_new = true;
                }
            }
        }
        let votes = album_votes(&tx, songs, &placements)?;

        let mut seen = HashSet::new();
        for (song, placement) in songs.iter().zip(placements) {
            if !seen.insert(song.id.as_str()) {
                continue;
            }
            let is_known = placement.source.is_some();
            let matched = if placement.forced_new {
                None
            } else {
                placement
                    .song_id
                    .or_else(|| index.find(&Identity::of_remote(song)).map(|(id, _)| id))
            };
            let (song_id, is_new) = match matched {
                Some(id) => (id, false),
                None => (Cuid::new(), true),
            };
            let source_id = placement.source.unwrap_or_default();
            tx.prepare_cached(
                "INSERT INTO sources (id, kind, local_id, server_id, remote_id, size, format, bitrate, cover_id, audio_hash)
                 VALUES (?1, 'song', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(id) DO UPDATE SET
                    audio_hash = COALESCE(excluded.audio_hash, sources.audio_hash),
                    size = excluded.size,
                    format = excluded.format,
                    bitrate = excluded.bitrate,
                    cover_id = excluded.cover_id",
            )?
            .execute(params![
                source_id,
                song_id,
                server_id,
                song.id,
                song.size,
                song.format,
                song.bitrate,
                song.cover_id,
                song.audio_hash
            ])?;
            if is_new || owns_metadata(&tx, &song_id, &source_id)? {
                if apple && !is_new && held_elsewhere(&tx, &song_id)? {
                    overlay_song(&tx, &mut cache, &song_id, &Details::of_remote(song))?;
                } else {
                    let voted = song.album_id.as_ref().and_then(|id| votes.get(id));
                    write_remote_song(&tx, &mut cache, &song_id, song, voted)?;
                }
            }
            if is_new {
                index.insert(song_id, Identity::of_remote(song));
                stats.added += 1;
            } else if is_known {
                stats.updated += 1;
            } else {
                stats.matched += 1;
            }
        }

        let complete = allow_removal && (!songs.is_empty() || known.is_empty());
        if complete {
            for (source_id, song_id) in known.into_values() {
                tx.prepare_cached("DELETE FROM sources WHERE id = ?1")?
                    .execute(params![source_id])?;
                stats.removed += delete_if_unused(&tx, &song_id)?;
            }
        }
        tx.execute(
            "UPDATE servers SET
                sync_marker = CASE WHEN sync_marker IS ?3 THEN ?2 ELSE sync_marker END,
                last_synced = DATETIME('now')
             WHERE id = ?1",
            params![server_id, marker.filter(|_| complete), marker_before],
        )?;
        tx.commit()?;
        Ok(stats)
    }

    pub fn apply_server_deletions(&self, server_id: &Cuid, remote_ids: &[String]) -> Result<usize> {
        if remote_ids.is_empty() {
            return Ok(0);
        }
        let mut removed = 0;
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        for remote_id in remote_ids {
            let found: Option<(String, Cuid)> = tx
                .query_row(
                    "SELECT id, local_id FROM sources
                     WHERE server_id = ?1 AND kind = 'song' AND remote_id = ?2",
                    params![server_id, remote_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((source_id, song_id)) = found {
                tx.execute("DELETE FROM sources WHERE id = ?1", params![source_id])?;
                removed += delete_if_unused(&tx, &song_id)?;
            }
        }
        tx.commit()?;
        Ok(removed)
    }

    pub fn set_server_sync_marker(&self, server_id: &Cuid, marker: &str) -> Result<()> {
        self.conn.lock().execute(
            "UPDATE servers SET sync_marker = ?2, last_synced = DATETIME('now') WHERE id = ?1",
            params![server_id, marker],
        )?;
        Ok(())
    }

    pub fn split_joined_credits(&self) -> Result<usize> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut cache = ScanCache::default();
        let split = split_joined_songs(&tx, &mut cache)? + split_joined_albums(&tx)?;
        tx.commit()?;
        Ok(split)
    }

    pub fn apple_artists_without_image(&self) -> Result<Vec<(Cuid, String)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT ar.id, ar.name FROM artists ar
             WHERE ar.image_id IS NULL
               AND EXISTS (SELECT 1 FROM songs_artists sa
                   JOIN sources src ON src.kind = 'song' AND src.local_id = sa.song_id
                   JOIN servers sv ON sv.id = src.server_id
                   WHERE sa.artist_id = ar.id AND sv.kind = 'apple')",
        )?;
        Ok(stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn merge_local_with_server_copies(&self) -> Result<usize> {
        const HAS_LOCAL: &str = "EXISTS (SELECT 1 FROM sources src WHERE src.kind = 'song'
             AND src.local_id = s.id AND src.server_id IS NULL)";
        const SERVER_ONLY: &str = "NOT EXISTS (SELECT 1 FROM sources src WHERE src.kind = 'song'
             AND src.local_id = s.id AND (src.server_id IS NULL OR src.manual))
             AND EXISTS (SELECT 1 FROM sources src WHERE src.kind = 'song' AND src.local_id = s.id)";
        let mut merged = 0;
        {
            let mut conn = self.conn.lock();
            let has_servers: bool = conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM sources WHERE server_id IS NOT NULL)",
                [],
                |row| row.get(0),
            )?;
            if !has_servers {
                return Ok(0);
            }
            let tx = conn.transaction()?;
            let remote = MatchIndex::load(&tx, SERVER_ONLY)?;
            if remote.songs.is_empty() {
                return Ok(0);
            }
            let local = MatchIndex::load(&tx, HAS_LOCAL)?;
            let mut claims: HashMap<Cuid, Vec<(&Cuid, Tier)>> = HashMap::new();
            for (remote_id, identity) in &remote.songs {
                if let Some((local_id, tier)) = local.find(identity) {
                    claims.entry(local_id).or_default().push((remote_id, tier));
                }
            }
            for (local_id, claimants) in claims {
                let winner = match claimants.as_slice() {
                    [(only, _)] => Some(*only),
                    many if many.iter().all(|(_, tier)| *tier == Tier::Audio) => {
                        let album = local.songs.get(&local_id).map(|song| &song.album);
                        let same: Vec<_> = many
                            .iter()
                            .filter(|(id, _)| remote.songs.get(*id).map(|s| &s.album) == album)
                            .collect();
                        match same.as_slice() {
                            [(only, _)] => Some(*only),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                if let Some(remote_id) = winner {
                    merge_songs(&tx, remote_id, &local_id)?;
                    merged += 1;
                }
            }
            merged += merge_apple_copies(&tx)?;
            tx.commit()?;
        }
        if merged > 0 {
            self.rebuild_search_index();
        }
        Ok(merged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::BatchTrack;
    use crate::db::test_util::*;
    use crate::models::{BadgeIcon, EventType, Song};

    fn remote(id: &str, title: &str, artist: &str, album: &str) -> RemoteSong {
        RemoteSong {
            id: id.to_string(),
            title: title.to_string(),
            artists: vec![artist.to_string()],
            album: Some(album.to_string()),
            album_id: Some(format!("remote-{album}")),
            duration: 180_000,
            ..Default::default()
        }
    }

    fn server(db: &Database, name: &str) -> Cuid {
        let id = Cuid::new();
        db.add_server(&id, name, "http://localhost", Some("u"), "token")
            .unwrap();
        id
    }

    fn scan_local(db: &Database, file: &str, title: &str, artist: &str, album: &str) {
        db.upsert_tracks(
            &[BatchTrack {
                title,
                artists: &[artist],
                album: Some(album),
                ..track(file, false)
            }],
            &mut ScanCache::default(),
        )
        .unwrap();
    }

    fn apply(db: &Database, server: &Cuid, songs: &[RemoteSong]) -> SyncStats {
        let before = db
            .get_servers()
            .unwrap()
            .into_iter()
            .find(|s| &s.id == server)
            .and_then(|s| s.sync_marker);
        db.apply_server_listing(server, songs, true, Some("m"), before.as_deref())
            .unwrap()
    }

    fn songs(db: &Database) -> i64 {
        count(db, "SELECT COUNT(*) FROM songs")
    }

    #[test]
    fn a_server_copy_of_a_local_song_is_deduplicated_and_keeps_local_tags() {
        let (db, path) = named_db("sync_match");
        scan_local(&db, "/music/1.flac", "Night Drive", "Ellis", "Dawn");
        let a = server(&db, "a");

        let mut copy = remote("r1", "night  drive", "ELLIS", "dawn");
        copy.duration += 1_500;
        let stats = apply(&db, &a, &[copy]);

        assert_eq!((stats.added, stats.matched), (0, 1));
        assert_eq!(songs(&db), 1);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM sources"), 2);
        let song = db.get_song_by_path("/music/1.flac").unwrap().unwrap();
        assert_eq!(
            (song.title.as_str(), song.duration),
            ("Night Drive", 180_000)
        );
        cleanup(&path);
    }

    fn apple_server(db: &Database) -> Cuid {
        let id = Cuid::new();
        db.add_apple_server(&id, "Apple Music", None).unwrap();
        id
    }

    #[test]
    fn local_server_and_apple_copies_become_one_song_with_three_sources() {
        let (db, path) = named_db("sync_three");
        scan_local(&db, "/music/1.flac", "Night Drive", "Ellis", "Dawn");
        let a = server(&db, "a");
        let apple = apple_server(&db);
        apply(&db, &a, &[remote("r1", "Night Drive", "Ellis", "Dawn")]);
        let mut copy = remote(
            "i.1",
            "Night Drive (feat. Mara)",
            "Ellis & Mara",
            "Dawn - Single",
        );
        copy.duration += 500;
        apply(&db, &apple, &[copy.clone()]);

        assert_eq!(db.merge_local_with_server_copies().unwrap(), 1);
        apply(&db, &apple, &[copy]);

        assert_eq!(songs(&db), 1);
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM sources WHERE kind = 'song'"),
            3
        );
        let song = db.get_song_by_path("/music/1.flac").unwrap().unwrap();
        assert_eq!(song.title, "Night Drive (feat. Mara)");
        let choices = db.remote_choices(&song.id).unwrap();
        assert_eq!(
            choices.first().map(|choice| choice.remote_id.as_str()),
            Some("r1")
        );
        cleanup(&path);
    }

    #[test]
    fn the_same_recording_merges_across_releases_but_other_recordings_do_not() {
        let (db, path) = named_db("sync_apple_recording");
        let a = server(&db, "a");
        let apple = apple_server(&db);
        let coded = |id: &str, title: &str, album: &str, isrc: &str| {
            let mut song = remote(id, title, "Ellis", album);
            song.isrc = Some(isrc.to_string());
            song
        };
        let mut alias = coded("r3", "Reef [VIP]", "Dawn", "AA3");
        alias.artists = vec!["TJ_Ellis".to_string()];
        apply(
            &db,
            &a,
            &[
                coded("r1", "Harbor", "Dawn", "AA1"),
                coded("r2", "Tide", "Dawn", "AA2"),
                alias,
            ],
        );
        apply(
            &db,
            &apple,
            &[
                coded("i.1", "Harbor", "Best Of", "AA1"),
                coded("i.2", "Tide", "Dawn", "BB9"),
                coded("i.3", "Reef (VIP)", "Best Of", "AA3"),
            ],
        );

        assert_eq!(db.merge_local_with_server_copies().unwrap(), 2);
        assert_eq!(songs(&db), 4);
        cleanup(&path);
    }

    #[test]
    fn apple_details_win_over_server_tags_and_stay() {
        let (db, path) = named_db("apple_priority");
        let a = server(&db, "a");
        let apple = apple_server(&db);
        let mut tagged = remote("r1", "harbour [live]", "TJ_Ellis", "Dawn");
        tagged.isrc = Some("AA1".to_string());
        tagged.genres = vec!["Tagged".to_string()];
        let mut official = remote("i.1", "Harbour (Live)", "Ellis", "Best Of");
        official.isrc = Some("AA1".to_string());
        official.genres = vec!["Official".to_string()];

        apply(&db, &a, std::slice::from_ref(&tagged));
        apply(&db, &apple, std::slice::from_ref(&official));
        assert_eq!(db.merge_local_with_server_copies().unwrap(), 1);
        apply(&db, &a, std::slice::from_ref(&tagged));
        apply(&db, &apple, std::slice::from_ref(&official));

        assert_eq!(songs(&db), 1);
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM songs WHERE title = 'Harbour (Live)'"
            ),
            1
        );
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM artists WHERE name = 'Ellis'"),
            1
        );
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM genres g JOIN songs_genres sg ON sg.genre_id = g.id WHERE g.name = 'Official'"
            ),
            1
        );
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM songs s JOIN albums al ON al.id = s.album_id WHERE al.title = 'Dawn'"
            ),
            1
        );
        cleanup(&path);
    }

    #[test]
    fn unsure_matches_stay_separate() {
        let (db, path) = named_db("sync_unsure");
        scan_local(&db, "/music/1.flac", "Song", "Ellis", "Dawn");
        let a = server(&db, "a");
        let mut longer = remote("long", "Song", "Ellis", "Dawn");
        longer.duration += 3_000;
        let mut numbered = remote("other-album", "Song", "Ellis", "Dusk");
        numbered.isrc = Some("AA1".into());

        apply(
            &db,
            &a,
            &[
                longer,
                numbered,
                remote("other-artist", "Song", "Mara", "Dawn"),
            ],
        );

        assert_eq!(songs(&db), 4);
        cleanup(&path);
    }

    #[test]
    fn two_candidates_are_ambiguous() {
        let (db, path) = named_db("sync_ambiguous");
        scan_local(&db, "/music/1.flac", "Song", "Ellis", "Dawn");
        scan_local(&db, "/music/2.flac", "Song", "Ellis", "Dawn");
        let a = server(&db, "a");

        apply(&db, &a, &[remote("r", "Song", "Ellis", "Dawn")]);

        assert_eq!(songs(&db), 3);
        assert_eq!(db.merge_local_with_server_copies().unwrap(), 0);
        cleanup(&path);
    }

    #[test]
    fn every_order_of_local_and_two_servers_gives_one_song() {
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            let (db, path) = named_db("sync_order");
            let a = server(&db, "a");
            let b = server(&db, "b");
            for step in order {
                match step {
                    0 => scan_local(&db, "/music/1.flac", "Song", "Ellis", "Dawn"),
                    1 => {
                        apply(&db, &a, &[remote("a1", "Song", "Ellis", "Dawn")]);
                    }
                    _ => {
                        apply(&db, &b, &[remote("b1", "song", "ellis", "DAWN")]);
                    }
                }
                db.merge_local_with_server_copies().unwrap();
            }
            assert_eq!(songs(&db), 1, "{order:?}");
            assert_eq!(count(&db, "SELECT COUNT(*) FROM sources"), 3, "{order:?}");
            assert_eq!(
                db.get_song_by_path("/music/1.flac").unwrap().unwrap().title,
                "Song",
                "{order:?}"
            );
            cleanup(&path);
        }
    }

    #[test]
    fn a_local_file_found_later_takes_over_without_losing_user_data() {
        let (db, path) = named_db("sync_local_later");
        let a = server(&db, "a");
        apply(&db, &a, &[remote("a1", "Song", "Ellis", "Dawn")]);
        let remote_song: Cuid = db
            .conn
            .lock()
            .query_row("SELECT id FROM songs", [], |row| row.get(0))
            .unwrap();
        db.set_favorite::<Song>(&remote_song, true).unwrap();
        let playlist = Cuid::new();
        db.upsert_playlist(&playlist, "Mix", None, false).unwrap();
        db.add_playlist_song(&playlist, &remote_song).unwrap();
        db.insert_event(EventType::Play, &remote_song, None, Some(0), 0.0)
            .unwrap();

        scan_local(&db, "/music/1.flac", "Song", "Ellis", "Dawn");
        assert_eq!(db.merge_local_with_server_copies().unwrap(), 1);

        let song = db.get_song_by_path("/music/1.flac").unwrap().unwrap();
        assert!(song.favorite);
        assert_eq!(songs(&db), 1);
        assert_eq!(
            db.get_playlist_songs(&playlist).unwrap()[0].song.id,
            song.id
        );
        assert_eq!(
            db.get_events_by_type(EventType::Play).unwrap()[0].song_id,
            song.id
        );
        cleanup(&path);
    }

    #[test]
    fn local_files_with_equal_tags_are_never_merged_by_metadata() {
        let (db, path) = named_db("sync_local_only");
        let a = server(&db, "a");
        apply(&db, &a, &[remote("x", "Unrelated", "Other", "Else")]);
        scan_local(&db, "/music/1.flac", "Song", "Ellis", "Dawn");
        scan_local(&db, "/music/2.flac", "Song", "Ellis", "Dawn");

        assert_eq!(db.merge_local_with_server_copies().unwrap(), 0);

        assert_eq!(songs(&db), 3);
        cleanup(&path);
    }

    #[test]
    fn removal_needs_a_complete_listing_and_spares_songs_with_user_data() {
        let (db, path) = named_db("sync_removal");
        let a = server(&db, "a");
        let all = [
            remote("keep", "Keep", "Ellis", "Dawn"),
            remote("loved", "Loved", "Ellis", "Dawn"),
            remote("plain", "Plain", "Ellis", "Dawn"),
        ];
        apply(&db, &a, &all);
        let loved: Cuid = db
            .conn
            .lock()
            .query_row("SELECT id FROM songs WHERE title = 'Loved'", [], |row| {
                row.get(0)
            })
            .unwrap();
        db.set_favorite::<Song>(&loved, true).unwrap();

        db.apply_server_listing(&a, &all[..1], false, Some("m"), Some("m"))
            .unwrap();
        assert_eq!(count(&db, "SELECT COUNT(*) FROM sources"), 3);
        assert_eq!(db.get_servers().unwrap()[0].sync_marker, None);
        apply(&db, &a, &[]);
        assert_eq!(songs(&db), 3, "an empty listing removes nothing");

        let stats = apply(&db, &a, &all[..1]);

        assert_eq!(stats.removed, 1);
        assert_eq!(songs(&db), 2);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM sources"), 1);
        assert!(db.get_song(&loved).unwrap().is_some());
        cleanup(&path);
    }

    #[test]
    fn a_renamed_remote_id_keeps_the_song() {
        let (db, path) = named_db("sync_rename");
        let a = server(&db, "a");
        apply(&db, &a, &[remote("old", "Song", "Ellis", "Dawn")]);
        let before: Cuid = db
            .conn
            .lock()
            .query_row("SELECT id FROM songs", [], |row| row.get(0))
            .unwrap();
        db.set_favorite::<Song>(&before, true).unwrap();

        apply(&db, &a, &[remote("new", "Song", "Ellis", "Dawn")]);

        assert!(db.get_song(&before).unwrap().unwrap().favorite);
        assert_eq!(songs(&db), 1);
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM sources WHERE remote_id = 'new'"),
            1
        );
        cleanup(&path);
    }

    #[test]
    fn unmatched_tracks_join_the_album_their_matched_siblings_use() {
        let (db, path) = named_db("sync_album_vote");
        scan_local(&db, "/music/1.flac", "One", "Ellis", "Dawn");
        let a = server(&db, "a");
        let mut one = remote("1", "One", "Ellis", "Dawn");
        let mut two = remote("2", "Two", "Ellis", "Dawn");
        one.album_artist = Some("Various Artists".into());
        two.album_artist = Some("Various Artists".into());

        apply(&db, &a, &[one, two]);

        assert_eq!(count(&db, "SELECT COUNT(*) FROM albums"), 1);
        assert_eq!(songs(&db), 2);
        cleanup(&path);
    }

    fn hashed(mut song: RemoteSong, hash: &str) -> RemoteSong {
        song.audio_hash = Some(hash.to_string());
        song
    }

    #[test]
    fn identical_audio_matches_even_when_every_tag_differs() {
        let (db, path) = named_db("sync_audio");
        scan_local(&db, "/music/1.flac", "Night Drive", "Ellis", "Dawn");
        let a = server(&db, "a");
        let mut copy = remote("r", "Totally Different", "Someone Else", "Another Album");
        copy.track_number = Some(9);
        copy.isrc = Some("ZZ0000000001".into());

        let stats = apply(&db, &a, &[hashed(copy, "/music/1.flac")]);

        assert_eq!((stats.added, stats.matched), (0, 1));
        assert_eq!(songs(&db), 1);
        let song = db.get_song_by_path("/music/1.flac").unwrap().unwrap();
        assert_eq!(song.title, "Night Drive");
        cleanup(&path);
    }

    #[test]
    fn audio_on_several_local_albums_needs_the_album_to_decide() {
        let (db, path) = named_db("sync_audio_albums");
        let dir = std::env::temp_dir().join(format!("vleer_audio_albums_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (best_of, album) = (
            dir.join("best.flac").to_string_lossy().into_owned(),
            dir.join("album.flac").to_string_lossy().into_owned(),
        );
        for file in [&best_of, &album] {
            std::fs::write(file, b"x").unwrap();
        }
        for (file, title) in [(&best_of, "Greatest Hits"), (&album, "The Album")] {
            db.upsert_tracks(
                &[BatchTrack {
                    title: "Song",
                    artists: &["Ellis"],
                    album: Some(title),
                    audio_hash: "shared",
                    ..track(file, false)
                }],
                &mut ScanCache::default(),
            )
            .unwrap();
        }
        assert_eq!(songs(&db), 2);
        let a = server(&db, "a");

        let on_album = hashed(remote("r1", "x", "y", "the album"), "shared");
        let elsewhere = hashed(remote("r2", "x", "y", "Unrelated"), "shared");
        let stats = apply(&db, &a, &[on_album, elsewhere]);

        assert_eq!((stats.matched, stats.added), (1, 1));
        assert_eq!(songs(&db), 3);
        std::fs::remove_dir_all(&dir).unwrap();
        cleanup(&path);
    }

    #[test]
    fn existing_duplicates_merge_once_their_audio_is_known() {
        let (db, path) = named_db("sync_audio_repair");
        scan_local(&db, "/music/1.flac", "Night Drive", "Ellis", "Dawn");
        let a = server(&db, "a");
        let copy = remote("r", "Other", "Someone", "Elsewhere");
        apply(&db, &a, std::slice::from_ref(&copy));
        assert_eq!(songs(&db), 2);
        assert_eq!(db.merge_local_with_server_copies().unwrap(), 0);

        apply(&db, &a, &[hashed(copy, "/music/1.flac")]);
        assert_eq!(db.merge_local_with_server_copies().unwrap(), 1);

        assert_eq!(songs(&db), 1);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM sources"), 2);
        cleanup(&path);
    }

    #[test]
    fn one_local_song_takes_only_the_server_copy_on_its_own_album() {
        let (db, path) = named_db("sync_audio_claims");
        scan_local(&db, "/music/1.flac", "Song", "Ellis", "Dawn");
        let a = server(&db, "a");
        apply(
            &db,
            &a,
            &[
                remote("single", "Song", "Ellis", "Dawn (Single)"),
                remote("album", "Song", "Ellis", "Dawn Album"),
            ],
        );
        assert_eq!(songs(&db), 3);
        let same =
            |id: &str, album: &str| hashed(remote(id, "Song", "Ellis", album), "/music/1.flac");

        apply(
            &db,
            &a,
            &[same("single", "Dawn (Single)"), same("album", "Dawn")],
        );

        assert_eq!(db.merge_local_with_server_copies().unwrap(), 1);
        assert_eq!(songs(&db), 2);
        cleanup(&path);
    }

    #[test]
    fn a_song_found_on_apple_music_shows_it_everywhere() {
        let (db, path) = named_db("apple-matches");
        let juuz = server(&db, "juuz");
        let apple = server(&db, "apple");
        db.conn
            .lock()
            .execute("UPDATE servers SET kind = 'apple' WHERE id = ?1", [&apple])
            .unwrap();
        apply(&db, &juuz, &[remote("one", "One", "Ellis", "Dawn")]);
        db.rebuild_origins();

        let pending = db.unmatched_apple_songs().unwrap();
        assert_eq!(pending.len(), 1);
        let song = pending[0].id.clone();
        let album = pending[0].album_id.clone().unwrap();
        assert_eq!(db.song_origin(&song).servers.len(), 1);

        db.store_apple_matches(&[(song.clone(), None)], false)
            .unwrap();
        assert!(db.unmatched_apple_songs().unwrap()[0].tried);

        db.store_apple_matches(&[(song.clone(), Some("42".to_string()))], true)
            .unwrap();
        db.store_apple_matches(&[(song.clone(), None)], true)
            .unwrap();
        assert!(db.unmatched_apple_songs().unwrap().is_empty());
        assert_eq!(db.apple_match(&song).unwrap().as_deref(), Some("42"));
        assert_eq!(db.song_origin(&song).servers.len(), 2);
        assert_eq!(db.album_origin(&album).servers.len(), 2);

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn origins_follow_where_songs_come_from() {
        let (db, path) = named_db("origins");
        scan_local(&db, "/music/1.flac", "Both", "Ellis", "Dawn");
        scan_local(&db, "/music/2.flac", "Local", "Ellis", "Dawn");
        let a = server(&db, "juuz");
        apply(
            &db,
            &a,
            &[
                remote("both", "Both", "Ellis", "Dawn"),
                remote("only", "Streamed", "Ellis", "Dawn"),
            ],
        );
        db.rebuild_search_index();
        let id = |title: &str| -> Cuid {
            db.conn
                .lock()
                .query_row("SELECT id FROM songs WHERE title = ?1", [title], |row| {
                    row.get(0)
                })
                .unwrap()
        };

        let both = db.song_origin(&id("Both"));
        assert_eq!(both.state, SourceState::OnDevice);
        assert_eq!(both.servers[0].name, "juuz");
        assert_eq!(both.describe(), "Local file, also on juuz");
        assert_eq!(db.song_origin(&id("Local")).describe(), "Local file");
        let streamed = db.song_origin(&id("Streamed"));
        assert_eq!(streamed.state, SourceState::Remote);
        assert_eq!(streamed.describe(), "Streamed from juuz");

        let album: Cuid = db
            .conn
            .lock()
            .query_row("SELECT id FROM albums", [], |row| row.get(0))
            .unwrap();
        let origin = db.album_origin(&album);
        assert_eq!((origin.songs, origin.local, origin.streamed), (3, 2, 1));
        assert_eq!(origin.state, SourceState::Remote);
        assert_eq!(
            origin.describe(),
            "2 local, 1 streamed. From this computer, juuz"
        );

        let playlist = Cuid::new();
        db.upsert_playlist(&playlist, "Mix", None, false).unwrap();
        assert_eq!(db.playlist_origin(&playlist).songs, 0);
        db.add_playlist_song(&playlist, &id("Streamed")).unwrap();
        assert_eq!(db.playlist_origin(&playlist).state, SourceState::Remote);
        db.clear_playlist(&playlist).unwrap();
        assert_eq!(db.playlist_origin(&playlist).songs, 0);

        let none = db.song_origin(&Cuid::new());
        assert_eq!(none.state, SourceState::Unavailable);
        cleanup(&path);
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|item| item.to_string()).collect()
    }

    fn known(list: &[&str]) -> HashSet<String> {
        list.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn playlist_changes_on_each_side_travel_to_the_other() {
        let plan = plan_playlist(
            &ids(&["a", "b", "c"]),
            &ids(&["a", "b", "c", "d"]),
            &ids(&["a", "c", "e"]),
            &known(&["a", "b", "c", "d", "e"]),
        );
        assert_eq!(plan.pull_add, ids(&["d"]));
        assert_eq!(plan.push_add, ids(&["e"]));
        assert_eq!(plan.push_remove, ids(&["b"]));
        assert!(plan.pull_remove.is_empty());

        let plan = plan_playlist(
            &ids(&["a", "b"]),
            &ids(&["a"]),
            &ids(&["a", "b"]),
            &known(&["a", "b"]),
        );
        assert_eq!(plan.pull_remove, ids(&["b"]));
        assert_eq!(
            plan,
            PlaylistPlan {
                pull_remove: ids(&["b"]),
                ..Default::default()
            }
        );
    }

    #[test]
    fn playlist_planning_keeps_duplicates_and_never_removes_what_it_cannot_see() {
        let plan = plan_playlist(
            &ids(&["a", "a"]),
            &ids(&["a", "a", "a"]),
            &ids(&["a"]),
            &known(&["a"]),
        );
        assert_eq!(plan.pull_add, ids(&["a"]));
        assert_eq!(plan.push_remove, ids(&["a"]));

        let plan = plan_playlist(&ids(&["gone"]), &ids(&["gone"]), &[], &known(&[]));
        assert_eq!(plan, PlaylistPlan::default());

        let both = plan_playlist(
            &ids(&["a"]),
            &ids(&["a", "x"]),
            &ids(&["a", "x"]),
            &known(&["a", "x"]),
        );
        assert_eq!(both, PlaylistPlan::default());
    }

    #[test]
    fn a_server_playlist_becomes_its_own_local_playlist_and_follows_pulls() {
        let (db, path) = named_db("playlist_import");
        let a = server(&db, "a");
        apply(
            &db,
            &a,
            &[
                remote("s1", "One", "Ellis", "Dawn"),
                remote("s2", "Two", "Ellis", "Dawn"),
            ],
        );
        let own = Cuid::new();
        db.upsert_playlist(&own, "Mix", None, false).unwrap();
        let map = db.server_song_map(&a).unwrap();
        let songs: Vec<Cuid> = ["s1", "s2", "s2", "unknown"]
            .iter()
            .filter_map(|id| map.remote_to_local.get(*id).cloned())
            .collect();

        let imported = db
            .create_synced_playlist(&a, "p1", "Mix", &songs, &ids(&["s1", "s2", "s2"]))
            .unwrap();

        assert_ne!(imported, own);
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM playlists WHERE name = 'Mix'"),
            2
        );
        assert_eq!(db.get_playlist_songs(&imported).unwrap().len(), 3);
        let linked = db.synced_playlists(&a).unwrap();
        let (source, local, _) = linked.get("p1").unwrap();
        assert_eq!(local, &imported);
        assert_eq!(db.playlist_base(source).unwrap(), ids(&["s1", "s2", "s2"]));

        let first = map.remote_to_local["s1"].clone();
        db.apply_playlist_pull(&imported, &[], &[first]).unwrap();
        assert_eq!(db.get_playlist_songs(&imported).unwrap().len(), 2);
        db.remove_server(&a).unwrap();
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM sources WHERE kind = 'playlist'"),
            0
        );
        assert_eq!(count(&db, "SELECT COUNT(*) FROM playlist_sync_entries"), 0);
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM playlists WHERE name = 'Mix'"),
            2
        );
        cleanup(&path);
    }

    #[test]
    fn only_songs_without_a_usable_image_ask_the_server_for_a_cover() {
        let (db, path) = named_db("server_covers");
        scan_local(&db, "/music/1.flac", "Local With Tags", "Ellis", "Dawn");
        scan_local(&db, "/music/2.flac", "Local Without Cover", "Ellis", "Dawn");
        let a = server(&db, "a");
        let with_cover = |id: &str, title: &str| {
            let mut song = remote(id, title, "Ellis", "Elsewhere");
            song.cover_id = Some(format!("cover-{id}"));
            song
        };
        let mut local_one = with_cover("l1", "Local With Tags");
        let mut local_two = with_cover("l2", "Local Without Cover");
        local_one.album = Some("Dawn".into());
        local_two.album = Some("Dawn".into());
        apply(
            &db,
            &a,
            &[
                with_cover("r1", "Server Only"),
                remote("r2", "Server Only No Cover", "Ellis", "Elsewhere"),
                local_one,
                local_two,
            ],
        );
        db.conn
            .lock()
            .execute(
                "UPDATE songs SET image_checked = 1 WHERE title = 'Local Without Cover'",
                [],
            )
            .unwrap();

        let mut titles: Vec<String> = db
            .songs_needing_server_cover(&a)
            .unwrap()
            .into_iter()
            .map(|(song, _)| db.get_song(&song).unwrap().unwrap().title)
            .collect();
        titles.sort();

        assert_eq!(titles, ["Local Without Cover", "Server Only"]);
        let song = db
            .songs_needing_server_cover(&a)
            .unwrap()
            .into_iter()
            .find(|(_, cover)| cover == "cover-r1")
            .unwrap()
            .0;
        db.store_song_image(&song, "image-1", Some(b"x")).unwrap();
        assert_eq!(db.songs_needing_server_cover(&a).unwrap().len(), 1);

        let playlist = Cuid::new();
        db.upsert_playlist(&playlist, "Mix", None, false).unwrap();
        assert!(
            db.set_playlist_cover_if_missing(&playlist, "image-1", None)
                .unwrap()
        );
        assert!(
            !db.set_playlist_cover_if_missing(&playlist, "image-2", Some(b"y"))
                .unwrap()
        );
        assert_eq!(
            db.get_playlist(&playlist)
                .unwrap()
                .unwrap()
                .image_id
                .as_deref(),
            Some("image-1")
        );
        cleanup(&path);
    }

    #[test]
    fn downloads_are_queued_finished_and_removed_per_song() {
        let (db, path) = named_db("downloads");
        scan_local(&db, "/music/1.flac", "Local", "Ellis", "Dawn");
        let a = server(&db, "a");
        apply(
            &db,
            &a,
            &[
                remote("l", "Local", "Ellis", "Dawn"),
                remote("r", "Remote Only", "Ellis", "Dawn"),
            ],
        );
        let id = |title: &str| -> Cuid {
            db.conn
                .lock()
                .query_row("SELECT id FROM songs WHERE title = ?1", [title], |row| {
                    row.get(0)
                })
                .unwrap()
        };
        let (local, remote_only) = (id("Local"), id("Remote Only"));
        db.rebuild_origins();

        assert_eq!(
            db.request_downloads(&[local, remote_only.clone()], true)
                .unwrap(),
            1
        );
        assert_eq!(
            db.request_downloads(std::slice::from_ref(&remote_only), true)
                .unwrap(),
            0
        );
        let pending = db.pending_downloads().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].choice.remote_id, "r");

        assert!(
            db.finish_download(&pending[0].source_id, "abc.flac", Some(900))
                .unwrap()
        );
        db.mark_downloaded(&remote_only);
        db.mark_downloaded(&remote_only);
        let album = db
            .get_song(&remote_only)
            .unwrap()
            .unwrap()
            .album_id
            .unwrap();
        let counts = db.album_origin(&album);
        assert_eq!((counts.downloaded, counts.streamed), (1, 0));
        db.rebuild_origins();
        let rebuilt = db.album_origin(&album);
        assert_eq!((rebuilt.downloaded, rebuilt.streamed), (1, 0));
        assert!(db.pending_downloads().unwrap().is_empty());
        assert_eq!(
            db.downloaded_file(&remote_only).unwrap().as_deref(),
            Some("abc.flac")
        );
        assert_eq!(
            db.request_downloads(std::slice::from_ref(&remote_only), true)
                .unwrap(),
            0
        );
        let origin = db.song_origin(&remote_only);
        assert_eq!(
            (origin.state, origin.downloaded, origin.streamed),
            (SourceState::OnDevice, 1, 0)
        );
        assert_eq!(db.download_files_for_server(&a).unwrap(), ["abc.flac"]);

        assert_eq!(
            db.remove_song_downloads(std::slice::from_ref(&remote_only))
                .unwrap(),
            ["abc.flac"]
        );
        assert_eq!(db.downloaded_file(&remote_only).unwrap(), None);
        assert_eq!(db.song_origin(&remote_only).state, SourceState::Remote);
        db.request_downloads(std::slice::from_ref(&remote_only), true)
            .unwrap();
        let again = db.pending_downloads().unwrap();
        assert!(
            db.finish_download(&again[0].source_id, "def.mp3", Some(128))
                .unwrap()
        );
        assert_eq!(db.remove_all_downloads().unwrap(), ["def.mp3"]);
        assert!(db.referenced_download_files().unwrap().is_empty());
        cleanup(&path);
    }

    #[test]
    fn a_download_batch_keeps_its_size_until_every_song_is_through() {
        let (db, path) = named_db("download_batch");
        let a = server(&db, "a");
        apply(
            &db,
            &a,
            &[
                remote("1", "One", "Ellis", "Dawn"),
                remote("2", "Two", "Ellis", "Dawn"),
            ],
        );
        let songs: Vec<Cuid> = {
            let conn = db.conn.lock();
            let mut stmt = conn.prepare("SELECT id FROM songs").unwrap();
            stmt.query_map([], |row| row.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        db.request_downloads(&songs, true).unwrap();
        let pending = db.pending_downloads().unwrap();
        db.finish_download(&pending[0].source_id, "one.flac", None)
            .unwrap();
        db.end_download_batch().unwrap();
        assert_eq!(db.download_batch().unwrap(), (1, 2));

        db.cancel_download_request(&pending[1].source_id).unwrap();
        assert_eq!(db.download_batch().unwrap(), (2, 2));
        assert!(db.pending_downloads().unwrap().is_empty());

        db.end_download_batch().unwrap();
        assert_eq!(db.download_batch().unwrap(), (0, 0));
        assert_eq!(db.request_downloads(&songs, true).unwrap(), 1);
        cleanup(&path);
    }

    #[test]
    fn config_entries_drive_the_servers_and_removed_ones_go_offline_without_loss() {
        let (db, path) = named_db("server_config");
        let a = server(&db, "a");
        apply(&db, &a, &[remote("1", "One", "Ellis", "Dawn")]);
        db.rebuild_origins();
        let song: Cuid = db
            .conn
            .lock()
            .query_row("SELECT id FROM songs", [], |row| row.get(0))
            .unwrap();

        db.apply_server_entries(&[]).unwrap();
        assert_eq!(db.get_servers().unwrap().len(), 1);
        let entries = db.server_entries().unwrap();
        db.mark_servers_written().unwrap();

        db.apply_server_entries(&[]).unwrap();
        assert!(db.get_servers().unwrap().is_empty());
        assert!(db.remote_choices(&song).unwrap().is_empty());
        assert_eq!(db.song_origin(&song).state, SourceState::Unavailable);

        db.apply_server_entries(&entries).unwrap();
        assert_eq!(db.get_servers().unwrap()[0].id, a);
        assert_eq!(db.song_origin(&song).state, SourceState::Remote);

        db.apply_server_entries(&[]).unwrap();
        assert_eq!(
            db.offline_server_id(&entries[0].url, entries[0].username.as_deref())
                .unwrap(),
            Some(a)
        );
        cleanup(&path);
    }

    #[test]
    fn apple_songs_can_be_downloaded_and_regular_copies_stay_preferred() {
        let (db, path) = named_db("downloadable_apple");
        let apple = Cuid::new();
        db.add_apple_server(&apple, "Apple Music", Some("me"))
            .unwrap();
        let other = server(&db, "a");
        apply(
            &db,
            &apple,
            &[
                remote("a1", "Apple Only", "Ellis", "Dawn"),
                remote("a2", "Both", "Ellis", "Dawn"),
            ],
        );
        apply(&db, &other, &[remote("s1", "Both", "Ellis", "Dawn")]);
        db.rebuild_origins();
        let id = |title: &str| -> Cuid {
            db.conn
                .lock()
                .query_row("SELECT id FROM songs WHERE title = ?1", [title], |row| {
                    row.get(0)
                })
                .unwrap()
        };
        let (apple_only, both) = (id("Apple Only"), id("Both"));
        let songs = [apple_only.clone(), both.clone()];

        assert_eq!(
            db.downloadable_songs(&songs, false).unwrap(),
            HashSet::from([both.clone()])
        );
        assert_eq!(db.request_downloads(&songs, false).unwrap(), 1);
        assert_eq!(
            db.downloadable_songs(&songs, true).unwrap(),
            HashSet::from(songs.clone())
        );
        assert_eq!(db.request_downloads(&songs, true).unwrap(), 1);
        let pending = db.pending_downloads().unwrap();
        assert_eq!(pending.len(), 2);
        let apple_pending = pending
            .iter()
            .find(|download| download.song_id == apple_only)
            .unwrap();
        assert_eq!(apple_pending.choice.server.kind, ServerKind::Apple);
        assert_eq!(apple_pending.choice.remote_id, "a1");
        let both_pending = pending
            .iter()
            .find(|download| download.song_id == both)
            .unwrap();
        assert_eq!(both_pending.choice.server.kind, ServerKind::Subsonic);
        assert_eq!(both_pending.choice.remote_id, "s1");
        cleanup(&path);
    }

    #[test]
    fn a_downloaded_apple_song_shows_the_downloaded_badge() {
        let (db, path) = named_db("apple_download_badge");
        let apple = Cuid::new();
        db.add_apple_server(&apple, "Apple Music", Some("me"))
            .unwrap();
        apply(&db, &apple, &[remote("a1", "Song", "Ellis", "Dawn")]);
        db.rebuild_origins();
        let (source_id, song_id): (Cuid, Cuid) = db
            .conn
            .lock()
            .query_row(
                "SELECT id, local_id FROM sources WHERE kind = 'song' AND server_id = ?1",
                [&apple],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            db.request_downloads(std::slice::from_ref(&song_id), true)
                .unwrap(),
            1
        );
        assert!(db.finish_download(&source_id, "song.m4a", None).unwrap());
        db.rebuild_origins();
        let badges = db.song_origin(&song_id).badges();
        assert_eq!(badges.len(), 1);
        assert_eq!(badges[0].icon, BadgeIcon::Downloaded);
        cleanup(&path);
    }

    #[test]
    fn apple_servers_stay_out_of_the_config_file_sync() {
        let (db, path) = named_db("server_apple");
        let apple = Cuid::new();
        db.add_apple_server(&apple, "Apple Music", Some("me"))
            .unwrap();
        db.mark_servers_written().unwrap();

        let servers = db.get_servers().unwrap();
        assert_eq!(servers[0].kind, ServerKind::Apple);
        assert!(db.server_entries().unwrap().is_empty());

        db.apply_server_entries(&[ServerEntry {
            name: "other".to_string(),
            url: "http://localhost".to_string(),
            auth: "token".to_string(),
            ..Default::default()
        }])
        .unwrap();

        let servers = db.get_servers().unwrap();
        assert!(
            servers
                .iter()
                .any(|server| server.id == apple && server.kind == ServerKind::Apple)
        );
        assert_eq!(servers.len(), 2);
        assert_eq!(db.server_entries().unwrap().len(), 1);
        cleanup(&path);
    }

    #[test]
    fn favorites_follow_whichever_side_changed() {
        let action = |base, local, server| plan_favorite(base, local, server);
        assert_eq!(
            action(None, true, false),
            FavoriteAction {
                local: true,
                push: Some(true),
                base: true
            }
        );
        assert_eq!(
            action(None, false, true),
            FavoriteAction {
                local: true,
                push: None,
                base: true
            }
        );
        assert_eq!(
            action(None, false, false),
            FavoriteAction {
                local: false,
                push: None,
                base: false
            }
        );
        assert_eq!(
            action(Some(true), true, false),
            FavoriteAction {
                local: false,
                push: None,
                base: false
            }
        );
        assert_eq!(
            action(Some(true), false, true),
            FavoriteAction {
                local: false,
                push: Some(false),
                base: false
            }
        );
        assert_eq!(
            action(Some(false), false, true),
            FavoriteAction {
                local: true,
                push: None,
                base: true
            }
        );
        assert_eq!(
            action(Some(true), true, true),
            FavoriteAction {
                local: true,
                push: None,
                base: true
            }
        );
        assert_eq!(
            action(Some(true), false, false),
            FavoriteAction {
                local: false,
                push: None,
                base: false
            }
        );
    }

    #[test]
    fn a_play_goes_to_one_server_preferring_one_that_forwards_it() {
        let (db, path) = named_db("scrobble_route");
        let first = server(&db, "first");
        let second = server(&db, "second");
        apply(&db, &first, &[remote("a", "Song", "Ellis", "Dawn")]);
        apply(&db, &second, &[remote("b", "Song", "Ellis", "Dawn")]);
        let song: Cuid = db
            .conn
            .lock()
            .query_row("SELECT id FROM songs", [], |row| row.get(0))
            .unwrap();

        let plain = db.scrobble_route(&song).unwrap().unwrap();
        assert_eq!(plain.choice.server.name, "first");
        assert!(!plain.scrobbles);

        db.set_server_scrobbles(&second, true).unwrap();
        let forwarding = db.scrobble_route(&song).unwrap().unwrap();
        assert_eq!(forwarding.choice.server.name, "second");
        assert_eq!(forwarding.choice.remote_id, "b");
        assert!(forwarding.scrobbles);
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM servers WHERE scrobbles = 1"),
            1
        );

        assert!(db.scrobble_route(&Cuid::new()).unwrap().is_none());
        cleanup(&path);
    }

    #[test]
    fn recordings_with_different_codes_never_merge() {
        let (db, path) = named_db("sync_codes");
        let a = server(&db, "a");
        let mut explicit = remote("explicit", "Song", "Ellis", "Dawn");
        explicit.isrc = Some("US-AAA-1".into());
        let mut clean = remote("clean", "Song", "Ellis", "Dawn");
        clean.isrc = Some("US-AAA-2".into());

        apply(&db, &a, &[explicit, clean]);

        assert_eq!(songs(&db), 2);
        scan_local(&db, "/music/1.flac", "Song", "Ellis", "Dawn");
        assert_eq!(
            db.merge_local_with_server_copies().unwrap(),
            0,
            "two server songs claim one local file"
        );
        assert_eq!(songs(&db), 3);
        cleanup(&path);
    }

    #[test]
    fn merging_a_server_song_keeps_its_album_favorite_and_pin() {
        let (db, path) = named_db("sync_album_flags");
        let a = server(&db, "a");
        let mut copy = remote("r", "Song", "Ellis", "Dawn");
        copy.album_artist = Some("Various Artists".into());
        apply(&db, &a, &[copy]);
        db.conn
            .lock()
            .execute("UPDATE albums SET favorite = 1, pinned = 1", [])
            .unwrap();
        scan_local(&db, "/music/1.flac", "Song", "Ellis", "Dawn");

        assert_eq!(db.merge_local_with_server_copies().unwrap(), 1);

        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM albums WHERE favorite = 1 AND pinned = 1"
            ),
            1
        );
        assert_eq!(count(&db, "SELECT COUNT(*) FROM albums"), 1);
        cleanup(&path);
    }

    #[test]
    fn a_marker_reset_during_a_listing_is_not_overwritten() {
        let (db, path) = named_db("sync_marker_race");
        let a = server(&db, "a");
        apply(&db, &a, &[remote("r", "Song", "Ellis", "Dawn")]);
        db.conn
            .lock()
            .execute("UPDATE servers SET sync_marker = ''", [])
            .unwrap();

        db.apply_server_listing(&a, &[], false, Some("new"), Some("m"))
            .unwrap();

        assert_eq!(
            db.get_servers().unwrap()[0].sync_marker.as_deref(),
            Some("")
        );
        cleanup(&path);
    }

    #[test]
    fn a_missing_local_file_is_not_dropped_because_a_server_has_the_song() {
        let (db, path) = named_db("sync_unplugged");
        scan_local(&db, "/gone/1.flac", "Song", "Ellis", "Dawn");
        let a = server(&db, "a");
        apply(&db, &a, &[remote("r", "Song", "Ellis", "Dawn")]);
        let id = song_id_for(&db, "/gone/1.flac");

        assert!(
            db.prune_redundant_sources(&["/gone/1.flac".to_string()])
                .unwrap()
                .is_empty()
        );

        db.upsert_tracks(
            &[BatchTrack {
                title: "Song",
                artists: &["Ellis"],
                album: Some("Moved"),
                audio_hash: "/gone/1.flac",
                ..track("/new/1.flac", false)
            }],
            &mut ScanCache::default(),
        )
        .unwrap();
        assert_eq!(song_id_for(&db, "/new/1.flac"), id);
        assert_eq!(songs(&db), 1);
        cleanup(&path);
    }

    #[test]
    fn removing_a_server_moves_playlist_entries_to_the_same_song_on_another_server() {
        let (db, path) = named_db("sync_remove_rehome");
        let a = server(&db, "a");
        let b = server(&db, "b");
        apply(
            &db,
            &a,
            &[
                remote("h", "Hello", "Ellis", "Dawn"),
                remote("only", "Gone", "Ellis", "Dawn"),
            ],
        );
        apply(&db, &b, &[remote("h2", "Hello", "Ellis", "Dawn (Deluxe)")]);
        assert_eq!(
            songs(&db),
            3,
            "different albums keep these apart at sync time"
        );
        let map = db.server_song_map(&a).unwrap();
        let (hello, gone) = (
            map.remote_to_local["h"].clone(),
            map.remote_to_local["only"].clone(),
        );
        let playlist = Cuid::new();
        db.upsert_playlist(&playlist, "Mine", None, false).unwrap();
        db.add_playlist_song(&playlist, &hello).unwrap();
        db.add_playlist_song(&playlist, &gone).unwrap();

        let outcome = db.remove_server(&a).unwrap();

        let twin = db.server_song_map(&b).unwrap().remote_to_local["h2"].clone();
        assert_eq!(outcome.remapped, [(hello, twin.clone())]);
        assert_eq!(outcome.deleted, [gone]);
        assert_eq!(db.playlist_songs_in_order(&playlist).unwrap(), [twin]);
        cleanup(&path);
    }

    #[test]
    fn removing_a_server_keeps_local_and_shared_songs() {
        let (db, path) = named_db("sync_remove_server");
        scan_local(&db, "/music/1.flac", "Local", "Ellis", "Dawn");
        let a = server(&db, "a");
        let b = server(&db, "b");
        apply(
            &db,
            &a,
            &[
                remote("l", "Local", "Ellis", "Dawn"),
                remote("s", "Shared", "Ellis", "Dawn"),
                remote("o", "Only A", "Ellis", "Dawn"),
            ],
        );
        apply(&db, &b, &[remote("s", "Shared", "Ellis", "Dawn")]);
        assert_eq!(db.count_songs_only_on_server(&a).unwrap(), (1, 0));

        assert_eq!(db.remove_server(&a).unwrap().removed, 1);

        assert_eq!(songs(&db), 2);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM sources"), 2);
        assert_eq!(db.get_servers().unwrap().len(), 1);
        cleanup(&path);
    }
}
