use crate::data::catalog::{self, Suggest};
use crate::data::config::Config;
use crate::data::db::{Database, plan_favorite, plan_playlist};
use crate::data::models::{Cuid, RemoteSong, Server, ServerEntry, ServerKind, SyncStats};
use crate::data::subsonic::{
    AuthKind, Client, Marker, PLAIN_PASSWORD_NEEDED, RemotePlaylist, is_juuz_song_id, normalize_url,
};
use crate::events::{BackgroundUiEvent, BackgroundUiNotifier};
use crate::executor::{Executor, Task};
use anyhow::{Context, Result, anyhow, bail};
use parking_lot::Mutex;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{info, warn};
use vleer_apple::{self as apple, AppleError};

const REFRESH_GAP: Duration = Duration::from_secs(60);
const EDIT_DELAY: Duration = Duration::from_secs(3);
const SECRETS_FILE: &str = "server-secrets.toml";
const APPLE_NAME: &str = "Apple Music";
const APPLE_SIGNED_OUT: &str = "signed out of apple music, sign in again";

#[cfg(not(any(target_os = "ios", target_os = "android", test)))]
mod os_keyring {
    use super::Cuid;

    const KEYRING_SERVICE: &str = "vleer";

    fn entry(server_id: &Cuid) -> keyring::Result<keyring::v1::Entry> {
        keyring::v1::Entry::new(KEYRING_SERVICE, server_id.as_str())
    }

    pub fn set(server_id: &Cuid, secret: &str) -> Result<(), String> {
        entry(server_id)
            .and_then(|entry| entry.set_password(secret))
            .map_err(|e| e.to_string())
    }

    pub fn get(server_id: &Cuid) -> Result<String, String> {
        entry(server_id)
            .and_then(|entry| entry.get_password())
            .map_err(|e| e.to_string())
    }

    pub fn delete(server_id: &Cuid) -> Result<(), String> {
        match entry(server_id).and_then(|entry| entry.delete_credential()) {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

#[cfg(all(target_os = "ios", not(test)))]
mod os_keyring {
    use super::Cuid;
    use apple_native_keyring_store::protected::Store;
    use keyring_core::api::CredentialStoreApi;
    use keyring_core::{Entry, Error};
    use std::collections::HashMap;

    const KEYRING_SERVICE: &str = "vleer";
    const ACCESS_POLICY: (&str, &str) = ("access-policy", "after-first-unlock-this-device-only");

    fn entry(server_id: &Cuid) -> keyring_core::Result<Entry> {
        Store::new()?.build(
            KEYRING_SERVICE,
            server_id.as_str(),
            Some(&HashMap::from([ACCESS_POLICY])),
        )
    }

    pub fn set(server_id: &Cuid, secret: &str) -> Result<(), String> {
        entry(server_id)
            .and_then(|entry| entry.set_password(secret))
            .map_err(|e| e.to_string())
    }

    pub fn get(server_id: &Cuid) -> Result<String, String> {
        entry(server_id)
            .and_then(|entry| entry.get_password())
            .map_err(|e| e.to_string())
    }

    pub fn delete(server_id: &Cuid) -> Result<(), String> {
        match entry(server_id).and_then(|entry| entry.delete_credential()) {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

#[cfg(all(target_os = "android", not(test)))]
mod os_keyring {
    use super::{Cuid, SECRET_VAULT, SecretVault};

    fn vault() -> Result<&'static dyn SecretVault, String> {
        SECRET_VAULT
            .get()
            .map(Box::as_ref)
            .ok_or_else(|| "the android keystore is not set up".to_string())
    }

    pub fn set(server_id: &Cuid, secret: &str) -> Result<(), String> {
        vault()?
            .save(server_id.as_str(), secret)
            .then_some(())
            .ok_or_else(|| "the android keystore could not save it".to_string())
    }

    pub fn get(server_id: &Cuid) -> Result<String, String> {
        vault()?
            .load(server_id.as_str())
            .ok_or_else(|| "the android keystore has no readable entry".to_string())
    }

    pub fn delete(server_id: &Cuid) -> Result<(), String> {
        vault()?
            .remove(server_id.as_str())
            .then_some(())
            .ok_or_else(|| "the android keystore could not delete it".to_string())
    }
}

#[cfg(test)]
mod os_keyring {
    use super::Cuid;

    const UNAVAILABLE: &str = "no os keyring in tests";

    pub fn set(_: &Cuid, _: &str) -> Result<(), String> {
        Err(UNAVAILABLE.to_string())
    }

    pub fn get(_: &Cuid) -> Result<String, String> {
        Err(UNAVAILABLE.to_string())
    }

    pub fn delete(_: &Cuid) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(target_os = "android")]
pub trait SecretVault: Send + Sync {
    fn save(&self, id: &str, secret: &str) -> bool;
    fn load(&self, id: &str) -> Option<String>;
    fn remove(&self, id: &str) -> bool;
}

#[cfg(target_os = "android")]
static SECRET_VAULT: std::sync::OnceLock<Box<dyn SecretVault>> = std::sync::OnceLock::new();

#[cfg(target_os = "android")]
pub fn set_secret_vault(vault: Box<dyn SecretVault>) {
    let _ = SECRET_VAULT.set(vault);
}

const SECRETS_IN_A_FILE: bool = cfg!(any(
    test,
    not(any(target_os = "ios", target_os = "android"))
));

pub fn migrate_file_secrets(db: &Database) {
    if SECRETS_IN_A_FILE {
        return;
    }
    let moved = move_secrets(&secret_file(db), |id, secret| {
        let id = Cuid::from(id.to_string());
        os_keyring::set(&id, secret)?;
        if os_keyring::get(&id)? != secret {
            return Err("the saved login did not read back".to_string());
        }
        Ok(())
    });
    if let Err(e) = moved {
        warn!("could not move the saved logins to secure storage: {e:#}");
    }
}

fn move_secrets(path: &Path, store: impl Fn(&str, &str) -> Result<(), String>) -> Result<()> {
    let mut secrets = read_secret_file(path)?;
    let before = secrets.len();
    secrets.retain(|id, secret| match store(id, secret) {
        Ok(()) => false,
        Err(e) => {
            warn!("could not move a saved login to secure storage: {e}");
            true
        }
    });
    if secrets.len() != before {
        write_secret_file(path, &secrets)?;
    }
    Ok(())
}

fn read_secret_file(path: &Path) -> Result<BTreeMap<String, String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).map_err(|_| anyhow!("server secrets file is damaged")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(e.into()),
    }
}

fn write_secret_file(path: &Path, secrets: &BTreeMap<String, String>) -> Result<()> {
    if secrets.is_empty() {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    let temporary = path.with_extension("part");
    let _ = std::fs::remove_file(&temporary);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(&temporary)?
        .write_all(toml::to_string(secrets)?.as_bytes())?;
    std::fs::rename(&temporary, path)?;
    Ok(())
}

fn secret_file(db: &Database) -> PathBuf {
    db.data_dir().join(SECRETS_FILE)
}

fn store_secret(db: &Database, server_id: &Cuid, secret: &str) -> Result<Option<PathBuf>> {
    match os_keyring::set(server_id, secret) {
        Ok(()) => {
            let path = secret_file(db);
            let mut secrets = read_secret_file(&path)?;
            if secrets.remove(server_id.as_str()).is_some() {
                write_secret_file(&path, &secrets)?;
            }
            Ok(None)
        }
        Err(e) if !SECRETS_IN_A_FILE => Err(anyhow!("could not save the login securely: {e}")),
        Err(e) => {
            warn!("os keyring unavailable, using a private file: {e}");
            let path = secret_file(db);
            let mut secrets = read_secret_file(&path)?;
            secrets.insert(server_id.to_string(), secret.to_string());
            write_secret_file(&path, &secrets)?;
            Ok(Some(path))
        }
    }
}

pub fn load_secret(db: &Database, server_id: &Cuid) -> Result<String> {
    if let Some(secret) = read_secret_file(&secret_file(db))?.remove(server_id.as_str()) {
        return Ok(secret);
    }
    os_keyring::get(server_id).map_err(|e| anyhow!("could not read the saved login: {e}"))
}

pub fn playback_secret_id(server_id: &Cuid) -> Cuid {
    Cuid::from(format!("{server_id}:fairplay"))
}

fn delete_secret(db: &Database, server_id: &Cuid) -> Result<()> {
    let path = secret_file(db);
    let mut secrets = read_secret_file(&path)?;
    if secrets.remove(server_id.as_str()).is_some() {
        write_secret_file(&path, &secrets)?;
    }
    if let Err(e) = os_keyring::delete(server_id) {
        warn!("could not delete the saved login: {e}");
    }
    Ok(())
}

fn fill_audio_hashes(local: &[(String, i32)], songs: &mut [RemoteSong]) {
    use rayon::prelude::*;
    let mut by_second: HashMap<i32, Vec<&str>> = HashMap::new();
    for (hash, duration) in local {
        by_second.entry(duration / 1000).or_default().push(hash);
    }
    songs.par_iter_mut().for_each(|song| {
        let (Some(album_id), true) = (&song.album_id, song.duration > 0) else {
            return;
        };
        let second = song.duration / 1000;
        song.audio_hash = (second - 1..=second + 1)
            .filter_map(|second| by_second.get(&second))
            .flatten()
            .find(|hash| is_juuz_song_id(hash, album_id, &song.id))
            .map(|hash| hash.to_string());
    });
}

#[derive(Clone, Debug)]
pub struct SyncProgress {
    pub stage: &'static str,
    pub songs: usize,
    pub total: Option<usize>,
    pub ratio: Option<f32>,
}

const DELTA_PREFIX: &str = "juuzsync:";

fn delta_seq(marker: Option<&str>) -> Option<i64> {
    marker?
        .strip_prefix(DELTA_PREFIX)?
        .split('#')
        .next()?
        .parse()
        .ok()
}

fn delta_stamp(seq: i64, local: &Option<Vec<(String, i32)>>) -> String {
    match local {
        Some(local) => format!("{DELTA_PREFIX}{seq}#{}", local.len()),
        None => format!("{DELTA_PREFIX}{seq}"),
    }
}

pub fn sync_with_client(
    db: &Database,
    server: &Server,
    client: &Client,
    force: bool,
    report: &dyn Fn(SyncProgress),
) -> Result<Option<SyncStats>> {
    ensure_subsonic(server)?;
    let local = if client.info.derives_song_ids_from_audio() {
        Some(db.local_audio_fingerprints()?)
    } else {
        None
    };
    if client.info.supports("juuzSync")
        && !force
        && let Some(seq) = delta_seq(server.sync_marker.as_deref())
        && server.sync_marker.as_deref() == Some(delta_stamp(seq, &local).as_str())
    {
        report(SyncProgress {
            stage: "Downloading changes",
            songs: 0,
            total: None,
            ratio: None,
        });
        let mut delta = client.juuz_sync(seq)?;
        if delta.token == seq {
            return Ok(None);
        }
        let songs = delta.songs.len();
        report(SyncProgress {
            stage: "Matching songs",
            songs,
            total: Some(songs),
            ratio: Some(0.88),
        });
        if let Some(local) = &local {
            fill_audio_hashes(local, &mut delta.songs);
        }
        report(SyncProgress {
            stage: "Saving",
            songs,
            total: Some(songs),
            ratio: Some(0.94),
        });
        let mut stats = db.apply_server_listing(&server.id, &delta.songs, false, None, None)?;
        stats.removed += db.apply_server_deletions(&server.id, &delta.deleted)?;
        db.set_server_sync_marker(&server.id, &delta_stamp(delta.token, &local))?;
        db.merge_local_with_server_copies()?;
        db.rebuild_search_index();
        return Ok(Some(stats));
    }
    let before = client.change_marker();
    let stamp = |marker: &Marker| match (marker, &local) {
        (Marker::At(at), Some(local)) => Some(format!("{at}#{}", local.len())),
        (Marker::At(at), None) => Some(at.clone()),
        _ => None,
    };
    if !force && stamp(&before).is_some() && stamp(&before) == server.sync_marker {
        return Ok(None);
    }
    let total = before.song_count();
    let mut listing = client.list_songs(total, &|ratio, songs| {
        report(SyncProgress {
            stage: "Downloading the song list",
            songs,
            total,
            ratio: ratio.map(|ratio| ratio * 0.85),
        })
    })?;
    let songs = listing.songs.len();
    let stage = |stage, ratio| {
        report(SyncProgress {
            stage,
            songs,
            total: Some(songs),
            ratio: Some(ratio),
        })
    };
    stage("Matching songs", 0.88);
    if let Some(local) = &local {
        fill_audio_hashes(local, &mut listing.songs);
    }
    stage("Saving", 0.94);
    let after = client.change_marker();
    let settled = before == after && before != Marker::Scanning;
    let marker = stamp(&after);
    let marker = marker.as_deref();
    let stats = db.apply_server_listing(
        &server.id,
        &listing.songs,
        settled && listing.complete,
        marker,
        server.sync_marker.as_deref(),
    )?;
    db.merge_local_with_server_copies()?;
    db.rebuild_search_index();
    if client.info.supports("juuzSync") {
        let token = client.juuz_sync(i64::MAX)?.token;
        db.set_server_sync_marker(&server.id, &delta_stamp(token, &local))?;
    }
    Ok(Some(stats))
}

fn sync_apple(
    db: &Database,
    server: &Server,
    session: &apple::Session,
    force: bool,
    report: &dyn Fn(SyncProgress),
) -> Result<(Option<SyncStats>, PlaylistOutcome)> {
    let storefront = session.storefront()?;
    let marker = session.library_marker()?;
    let stats = if !force && server.sync_marker.as_deref() == Some(marker.as_str()) {
        None
    } else {
        Some(read_apple_songs(db, server, session, &marker, report)?)
    };
    let source = ApplePlaylists {
        session,
        storefront: &storefront,
    };
    let playlists = playlists_or_log(db, server, &source);
    if let Err(e) = push_apple_favorites(db, server, session) {
        warn!("favorite sync of {} failed: {e:#}", server.name);
    }
    Ok((stats, playlists))
}

fn read_apple_songs(
    db: &Database,
    server: &Server,
    session: &apple::Session,
    marker: &str,
    report: &dyn Fn(SyncProgress),
) -> Result<SyncStats> {
    let songs = session.all_library_songs(&|ratio, songs| {
        report(SyncProgress {
            stage: "Downloading the song list",
            songs,
            total: None,
            ratio: ratio.map(|ratio| ratio * 0.85),
        })
    })?;
    let stage = |stage, ratio| {
        report(SyncProgress {
            stage,
            songs: songs.len(),
            total: Some(songs.len()),
            ratio: Some(ratio),
        })
    };
    stage("Matching songs", 0.88);
    stage("Saving", 0.94);
    let stats = db.apply_server_listing(
        &server.id,
        &songs,
        true,
        Some(marker),
        server.sync_marker.as_deref(),
    )?;
    db.merge_local_with_server_copies()?;
    db.split_joined_credits()?;
    db.rebuild_search_index();
    Ok(stats)
}

fn push_apple_favorites(db: &Database, server: &Server, session: &apple::Session) -> Result<()> {
    let mut bases = Vec::new();
    for (source, remote, _, local, base) in db.favorite_links(&server.id)? {
        if local == base.unwrap_or(false) {
            continue;
        }
        let sent = if local {
            session.love(&remote)
        } else {
            session.unlove(&remote)
        };
        match sent {
            Ok(()) => bases.push((source, local)),
            Err(e) => warn!("could not update a favorite on {}: {e:#}", server.name),
        }
    }
    db.apply_favorites(&[], &bases)
}

fn playlists_or_log(
    db: &Database,
    server: &Server,
    source: &impl PlaylistSource,
) -> PlaylistOutcome {
    sync_playlists(db, server, source).unwrap_or_else(|e| {
        warn!("playlist sync of {} failed: {e:#}", server.name);
        PlaylistOutcome {
            changed: false,
            covers: Vec::new(),
        }
    })
}

fn failure_text(error: &anyhow::Error) -> String {
    match error.downcast_ref::<AppleError>() {
        Some(AppleError::SignedOut(_)) => APPLE_SIGNED_OUT.to_string(),
        _ => error.to_string(),
    }
}

trait PlaylistSource {
    fn list_playlists(&self) -> Result<Vec<RemotePlaylist>>;
    fn playlist_entries(&self, id: &str) -> Result<Vec<String>>;
    fn username(&self) -> Option<&str>;
    fn update_playlist(&self, id: &str, add: &[String], remove: &[usize]) -> Result<()>;
    fn create_playlist(&self, name: &str, songs: &[String]) -> Result<String>;
    fn follows_names(&self) -> bool {
        false
    }
    fn can_remove(&self) -> bool {
        true
    }
    fn owns(&self, owner: Option<&str>) -> bool {
        match (owner, self.username()) {
            (Some(owner), Some(me)) => owner.eq_ignore_ascii_case(me),
            _ => false,
        }
    }
}

impl PlaylistSource for Client {
    fn list_playlists(&self) -> Result<Vec<RemotePlaylist>> {
        Client::list_playlists(self)
    }

    fn playlist_entries(&self, id: &str) -> Result<Vec<String>> {
        Client::playlist_entries(self, id)
    }

    fn username(&self) -> Option<&str> {
        Client::username(self)
    }

    fn update_playlist(&self, id: &str, add: &[String], remove: &[usize]) -> Result<()> {
        Client::update_playlist(self, id, add, remove)
    }

    fn create_playlist(&self, name: &str, songs: &[String]) -> Result<String> {
        Client::create_playlist(self, name, songs)
    }
}

struct ApplePlaylists<'a> {
    session: &'a apple::Session,
    storefront: &'a str,
}

impl PlaylistSource for ApplePlaylists<'_> {
    fn list_playlists(&self) -> Result<Vec<RemotePlaylist>> {
        self.session.library_playlists()
    }

    fn playlist_entries(&self, id: &str) -> Result<Vec<String>> {
        self.session.library_playlist_tracks(id, self.storefront)
    }

    fn username(&self) -> Option<&str> {
        None
    }

    fn update_playlist(&self, id: &str, add: &[String], _remove: &[usize]) -> Result<()> {
        if add.is_empty() {
            return Ok(());
        }
        self.session.add_playlist_tracks(id, add)
    }

    fn create_playlist(&self, name: &str, songs: &[String]) -> Result<String> {
        self.session.create_playlist(name, songs)
    }

    fn follows_names(&self) -> bool {
        true
    }

    fn can_remove(&self) -> bool {
        false
    }

    fn owns(&self, _owner: Option<&str>) -> bool {
        true
    }
}

trait CoverSource {
    fn cover(&self, id: &str) -> Result<Vec<u8>>;
}

impl CoverSource for Client {
    fn cover(&self, id: &str) -> Result<Vec<u8>> {
        self.cover_art(id, 600)
    }
}

impl CoverSource for apple::Session {
    fn cover(&self, id: &str) -> Result<Vec<u8>> {
        apple::Session::cover(self, id)
    }
}

fn first_positions(list: &[String], wanted: &[String]) -> Vec<usize> {
    let mut used = vec![false; list.len()];
    wanted
        .iter()
        .filter_map(|id| {
            let position = (0..list.len()).find(|&i| !used[i] && &list[i] == id)?;
            used[position] = true;
            Some(position)
        })
        .collect()
}

pub fn sync_favorites(db: &Database, server: &Server, client: &Client) -> Result<bool> {
    ensure_subsonic(server)?;
    let starred = client.starred_song_ids()?;
    let links = db.favorite_links(&server.id)?;
    let believed = links.iter().filter(|link| link.4 == Some(true)).count();
    if starred.is_empty() && believed >= 3 {
        warn!(
            "{} listed no favorites although {believed} were known, so favorites were left alone",
            server.name
        );
        return Ok(false);
    }
    let mut local_updates: HashMap<Cuid, (bool, bool)> = HashMap::new();
    let mut bases = Vec::new();
    let mut star = Vec::new();
    let mut unstar = Vec::new();
    for (source, remote, song, local, base) in links {
        let server_now = starred.contains(&remote);
        let action = plan_favorite(base, local, server_now);
        if action.local != local {
            let entry = local_updates
                .entry(song.clone())
                .or_insert((action.local, local));
            entry.0 |= action.local;
        }
        match action.push {
            Some(true) => star.push((source.clone(), remote.clone())),
            Some(false) => unstar.push((source.clone(), remote.clone())),
            None => {}
        }
        if base != Some(action.base) && action.push.is_none() {
            bases.push((source, action.base));
        }
    }
    for (ids, starred) in [(&star, true), (&unstar, false)] {
        let remote: Vec<String> = ids.iter().map(|(_, remote)| remote.clone()).collect();
        match client.set_starred(&remote, starred) {
            Ok(()) => bases.extend(ids.iter().map(|(source, _)| (source.clone(), starred))),
            Err(e) => warn!("could not update favorites on {}: {e}", server.name),
        }
    }
    let changed = !local_updates.is_empty();
    if changed || !bases.is_empty() {
        let updates: Vec<(Cuid, bool, bool)> = local_updates
            .into_iter()
            .map(|(song, (favorite, seen))| (song, favorite, seen))
            .collect();
        db.apply_favorites(&updates, &bases)?;
    }
    Ok(changed)
}

pub struct PlaylistOutcome {
    pub changed: bool,
    pub covers: Vec<(Cuid, String)>,
}

fn remote_ids_for_local(
    songs: &[Cuid],
    map: &crate::data::db::ServerSongMap,
    remote: &[String],
    base: &[String],
) -> Vec<String> {
    fn pool(list: &[String]) -> HashMap<&str, usize> {
        let mut counts = HashMap::new();
        for id in list {
            *counts.entry(id.as_str()).or_default() += 1;
        }
        counts
    }
    let mut in_remote = pool(remote);
    let mut in_base = pool(base);
    let take = |pool: &mut HashMap<&str, usize>, id: &str| match pool.get_mut(id) {
        Some(count) if *count > 0 => {
            *count -= 1;
            true
        }
        _ => false,
    };
    songs
        .iter()
        .filter_map(|song| {
            let candidates = map.local_to_remote.get(song)?;
            let chosen = candidates
                .iter()
                .find(|id| take(&mut in_remote, id))
                .or_else(|| candidates.iter().find(|id| take(&mut in_base, id)))
                .or_else(|| candidates.first())?;
            take(&mut in_base, chosen);
            Some(chosen.clone())
        })
        .collect()
}

fn sync_one_playlist(
    db: &Database,
    client: &impl PlaylistSource,
    list: &RemotePlaylist,
    entries: &[String],
    link: &(Cuid, Cuid, bool),
    songs: &crate::data::db::ServerSongMap,
) -> Result<bool> {
    let (source, local, _) = link;
    let known: HashSet<String> = songs.remote_to_local.keys().cloned().collect();
    let to_local = |ids: &[String]| -> Vec<Cuid> {
        ids.iter()
            .filter_map(|id| songs.remote_to_local.get(id).cloned())
            .collect()
    };
    let mapped = |ids: &[String]| -> Vec<String> {
        ids.iter()
            .filter(|id| known.contains(*id))
            .cloned()
            .collect()
    };

    let base = db.playlist_base(source)?;
    let local_songs = db.playlist_songs_in_order(local)?;
    let local_now = remote_ids_for_local(&local_songs, songs, entries, &base);
    let plan = plan_playlist(&base, entries, &local_now, &known);

    let mut changed = false;
    let (add, remove) = (to_local(&plan.pull_add), to_local(&plan.pull_remove));
    if !add.is_empty() || !remove.is_empty() {
        db.apply_playlist_pull(local, &add, &remove)?;
        changed = true;
    }

    let removing: &[String] = if client.can_remove() {
        &plan.push_remove
    } else {
        &[]
    };
    let mut after = entries.to_vec();
    if client.owns(list.owner.as_deref())
        && !list.readonly
        && (!plan.push_add.is_empty() || !removing.is_empty())
    {
        let indexes = first_positions(entries, removing);
        client.update_playlist(&list.id, &plan.push_add, &indexes)?;
        let mut removed = vec![false; entries.len()];
        for index in &indexes {
            removed[*index] = true;
        }
        after = entries
            .iter()
            .enumerate()
            .filter(|(index, _)| !removed[*index])
            .map(|(_, id)| id.clone())
            .chain(plan.push_add.iter().cloned())
            .collect();
    }
    db.set_playlist_base(source, &mapped(&after))?;
    Ok(changed)
}

#[allow(private_bounds)]
pub fn sync_playlists(
    db: &Database,
    server: &Server,
    client: &impl PlaylistSource,
) -> Result<PlaylistOutcome> {
    let songs = db.server_song_map(&server.id)?;
    let remote_lists = client.list_playlists()?;
    let linked = db.synced_playlists(&server.id)?;
    let mut changed = false;
    let mut seen = HashSet::new();
    let mut covers = Vec::new();

    for list in &remote_lists {
        seen.insert(list.id.as_str());
        let link = linked.get(&list.id);
        if link.is_some_and(|(_, _, ignored)| *ignored) {
            continue;
        }
        let entries = match client.playlist_entries(&list.id) {
            Ok(entries) => entries,
            Err(e) => {
                warn!("could not read playlist {}: {e}", list.name);
                continue;
            }
        };
        if list.song_count.is_some_and(|count| count != entries.len()) {
            warn!(
                "playlist {} was skipped: the server listed {} of {:?} songs",
                list.name,
                entries.len(),
                list.song_count
            );
            continue;
        }
        let Some(link) = link else {
            let mapped: Vec<String> = entries
                .iter()
                .filter(|id| songs.remote_to_local.contains_key(*id))
                .cloned()
                .collect();
            let local_songs: Vec<Cuid> = entries
                .iter()
                .filter_map(|id| songs.remote_to_local.get(id).cloned())
                .collect();
            let created =
                db.create_synced_playlist(&server.id, &list.id, &list.name, &local_songs, &mapped)?;
            covers.extend(list.cover_id.clone().map(|cover| (created, cover)));
            changed = true;
            continue;
        };
        if client.follows_names()
            && let Some(playlist) = db.get_playlist(&link.1)?
            && playlist.name != list.name
        {
            db.upsert_playlist(
                &link.1,
                &list.name,
                playlist.image_id.as_deref(),
                playlist.pinned,
            )?;
            changed = true;
        }
        match sync_one_playlist(db, client, list, &entries, link, &songs) {
            Ok(pulled) => changed |= pulled,
            Err(e) => {
                warn!("playlist {} was not synced: {e:#}", list.name);
                continue;
            }
        }
        if let Some(cover) = &list.cover_id
            && db
                .get_playlist(&link.1)?
                .is_some_and(|playlist| playlist.image_id.is_none())
        {
            covers.push((link.1.clone(), cover.clone()));
        }
    }

    if !remote_lists.is_empty() {
        for (remote_id, (source, _, _)) in &linked {
            if !seen.contains(remote_id.as_str()) {
                db.unlink_playlist(source)?;
            }
        }
    }
    Ok(PlaylistOutcome { changed, covers })
}

pub struct PushOutcome {
    pub pushed: usize,
    pub skipped: usize,
}

#[allow(private_bounds)]
pub fn push_playlist(
    db: &Database,
    server: &Server,
    client: &impl PlaylistSource,
    playlist_id: &Cuid,
) -> Result<PushOutcome> {
    if db.playlist_server_ids(playlist_id)?.contains(&server.id) {
        bail!("this playlist is already synced with {}", server.name);
    }
    let playlist = db
        .get_playlist(playlist_id)?
        .context("this playlist no longer exists")?;
    let songs = db.playlist_songs_in_order(playlist_id)?;
    let map = db.server_song_map(&server.id)?;
    let remote: Vec<String> = songs
        .iter()
        .filter_map(|song| map.local_to_remote.get(song)?.first().cloned())
        .collect();
    if remote.is_empty() {
        bail!("none of the songs in this playlist are on {}", server.name);
    }
    let name = match playlist.name.trim() {
        "" => "Playlist",
        name => name,
    };
    let remote_id = client.create_playlist(name, &remote)?;
    db.link_playlist(playlist_id, &server.id, &remote_id, &remote)?;
    Ok(PushOutcome {
        pushed: remote.len(),
        skipped: songs.len() - remote.len(),
    })
}

fn ensure_subsonic(server: &Server) -> Result<()> {
    if server.kind != ServerKind::Subsonic {
        bail!("{} is not an opensubsonic server", server.name);
    }
    Ok(())
}

fn connect_saved(db: &Database, server: &Server) -> Result<Client> {
    ensure_subsonic(server)?;
    let auth = AuthKind::parse(&server.auth).context("unknown login type")?;
    let secret = load_secret(db, &server.id)?;
    Client::connect(
        &server.url,
        auth,
        server.username.as_deref().unwrap_or_default(),
        &secret,
    )
}

async fn fetch_server_covers(
    db: &Database,
    server: &Server,
    source: &impl CoverSource,
    playlists: Vec<(Cuid, String)>,
    artists: Vec<(Cuid, String)>,
) -> bool {
    use crate::data::images::prepare_image;
    let mut stored = false;
    let mut failed: HashSet<String> = HashSet::new();

    let written: std::sync::Mutex<HashMap<String, String>> = Default::default();
    let mut load = async |cover: &str| -> Option<(String, Option<Vec<u8>>)> {
        if failed.contains(cover) {
            return None;
        }
        let known = written.lock().unwrap().get(cover).cloned();
        if let Some(id) = known {
            return Some((id, None));
        }
        let bytes = match source.cover(cover) {
            Ok(bytes) => bytes,
            Err(_) => {
                failed.insert(cover.to_string());
                return None;
            }
        };
        match prepare_image(db, bytes).await {
            Ok((image_id, encoded)) => Some((image_id, encoded)),
            Err(_) => {
                failed.insert(cover.to_string());
                None
            }
        }
    };

    for (playlist, cover) in playlists {
        if let Some((image_id, encoded)) = load(&cover).await
            && let Ok(done) =
                db.set_playlist_cover_if_missing(&playlist, &image_id, encoded.as_deref())
        {
            written.lock().unwrap().insert(cover.clone(), image_id);
            stored |= done;
        }
    }

    for (artist, cover) in artists {
        if let Some((image_id, encoded)) = load(&cover).await
            && let Ok(done) = db.set_artist_image_if_missing(&artist, &image_id, encoded.as_deref())
        {
            written.lock().unwrap().insert(cover.clone(), image_id);
            stored |= done;
        }
    }

    let songs = db
        .songs_needing_server_cover(&server.id)
        .unwrap_or_default();
    for (song, cover) in songs {
        if let Some((image_id, encoded)) = load(&cover).await
            && db
                .store_song_image(&song, &image_id, encoded.as_deref())
                .and_then(|()| db.apply_server_cover(&server.id, &song, &cover))
                .is_ok()
        {
            written.lock().unwrap().insert(cover.clone(), image_id);
            stored = true;
        }
    }
    stored
}

pub struct Login {
    pub name: String,
    pub url: String,
    pub username: String,
    pub password: String,
    pub api_key: String,
    pub allow_plain_password: bool,
}

pub enum AppleLogin {
    MusicToken(String),
    Account { apple_id: String, password: String },
}

#[derive(Clone, Debug)]
pub enum ServerStatus {
    Syncing(SyncProgress),
    Failed(String),
}

#[derive(Clone, Debug, Default)]
pub enum ConnectStatus {
    #[default]
    Idle,
    Connecting,
    Connected {
        secret_file: Option<PathBuf>,
    },
    Failed(String),
}

impl ConnectStatus {
    pub fn needs_plain_password(&self) -> bool {
        matches!(self, Self::Failed(message) if message == PLAIN_PASSWORD_NEEDED)
    }
}

#[derive(Default)]
struct State {
    servers: HashMap<Cuid, ServerStatus>,
    removing: HashSet<Cuid>,
    read: HashSet<Cuid>,
    checked: Option<Instant>,
    edits: u64,
    connect: (Option<Cuid>, ConnectStatus),
}

#[derive(Clone)]
pub struct SyncManager {
    executor: Executor,
    notifier: Option<BackgroundUiNotifier>,
    state: Arc<Mutex<State>>,
    running: Arc<futures::lock::Mutex<()>>,
}

gpui_global!(SyncManager);

impl SyncManager {
    pub fn new(executor: Executor, notifier: Option<BackgroundUiNotifier>, db: Database) -> Self {
        let manager = Self {
            executor,
            notifier,
            state: Arc::default(),
            running: Arc::default(),
        };
        manager.sync_all(db.clone(), false);
        let listener = manager.clone();
        let edited = db.clone();
        db.on_edit(move || listener.sync_edits(edited.clone()));
        manager
    }

    pub fn refresh(&self, db: Database) {
        {
            let mut state = self.state.lock();
            if state.checked.is_some_and(|at| at.elapsed() < REFRESH_GAP) {
                return;
            }
            state.checked = Some(Instant::now());
        }
        self.sync_all(db, false);
    }

    fn sync_edits(&self, db: Database) {
        let edit = {
            let mut state = self.state.lock();
            state.edits += 1;
            state.edits
        };
        let manager = self.clone();
        self.executor
            .spawn(async move {
                manager.executor.timer(EDIT_DELAY).await;
                if manager.state.lock().edits == edit {
                    manager.sync_servers(&db, false, None).await;
                }
            })
            .detach();
    }

    pub fn status(&self, server_id: &Cuid) -> Option<ServerStatus> {
        self.state.lock().servers.get(server_id).cloned()
    }

    pub fn is_removing(&self, server_id: &Cuid) -> bool {
        self.state.lock().removing.contains(server_id)
    }

    pub fn connect_status(&self) -> (Option<Cuid>, ConnectStatus) {
        self.state.lock().connect.clone()
    }

    pub fn reset_connect_status(&self) {
        let mut state = self.state.lock();
        if !matches!(state.connect.1, ConnectStatus::Connecting) {
            state.connect = Default::default();
        }
    }

    fn notify(&self, event: BackgroundUiEvent) {
        if let Some(notifier) = &self.notifier {
            notifier.notify(event);
        }
    }

    fn set_progress(&self, server: &Server, progress: SyncProgress) {
        self.state
            .lock()
            .servers
            .insert(server.id.clone(), ServerStatus::Syncing(progress));
    }

    pub fn any_syncing(&self) -> bool {
        self.state
            .lock()
            .servers
            .values()
            .any(|status| matches!(status, ServerStatus::Syncing(_)))
    }

    fn set_server_status(&self, id: &Cuid, status: Option<ServerStatus>) {
        {
            let mut state = self.state.lock();
            match status {
                Some(status) => state.servers.insert(id.clone(), status),
                None => state.servers.remove(id),
            };
        }
        self.notify(BackgroundUiEvent::ServersChanged);
    }

    fn set_connect_status(&self, target: Option<Cuid>, status: ConnectStatus) {
        self.state.lock().connect = (target, status);
        self.notify(BackgroundUiEvent::ServersChanged);
    }

    async fn sync_servers(&self, db: &Database, force: bool, only: Option<&Cuid>) {
        let _running = self.running.lock().await;
        if only.is_none() {
            self.state.lock().checked = Some(Instant::now());
        }
        let servers = match db.get_servers() {
            Ok(servers) => servers,
            Err(e) => {
                warn!("could not load servers: {e}");
                return;
            }
        };
        for server in servers
            .into_iter()
            .filter(|server| only.is_none_or(|id| &server.id == id))
        {
            self.set_progress(
                &server,
                SyncProgress {
                    stage: "Connecting",
                    songs: 0,
                    total: None,
                    ratio: None,
                },
            );
            self.notify(BackgroundUiEvent::ServersChanged);
            if server.kind == ServerKind::Apple {
                self.sync_apple_server(db, &server, force).await;
                continue;
            }
            let outcome = (|| {
                let auth = AuthKind::parse(&server.auth).context("unknown login type")?;
                let secret = load_secret(db, &server.id)?;
                let username = server.username.as_deref().unwrap_or_default();
                let client = Client::connect(&server.url, auth, username, &secret)?;
                let forwards = client.forwarding_status().and_then(|status| match status {
                    (Some(true), _) | (_, Some(true)) => Some(true),
                    (Some(false), Some(false)) => Some(false),
                    _ => None,
                });
                if let Some(forwards) = forwards.filter(|forwards| *forwards != server.scrobbles)
                    && db.set_server_scrobbles(&server.id, forwards).is_ok()
                {
                    self.notify(BackgroundUiEvent::ServerConfigChanged);
                }
                let stats = sync_with_client(db, &server, &client, force, &|progress| {
                    self.set_progress(&server, progress)
                })?;
                let playlists = playlists_or_log(db, &server, &client);
                let favorites = sync_favorites(db, &server, &client).unwrap_or_else(|e| {
                    warn!("favorite sync of {} failed: {e:#}", server.name);
                    false
                });
                Ok::<_, anyhow::Error>((stats, playlists, favorites, client))
            })();
            match outcome {
                Ok((stats, playlists, favorites, client)) => {
                    self.set_server_status(&server.id, None);
                    if let Some(stats) = &stats {
                        info!("synced {}: {stats:?}", server.name);
                    }
                    if stats.is_some() || playlists.changed || favorites {
                        self.notify(BackgroundUiEvent::LibraryDataChanged);
                    }
                    if fetch_server_covers(db, &server, &client, playlists.covers, Vec::new()).await
                    {
                        self.notify(BackgroundUiEvent::CoversChanged);
                        self.notify(BackgroundUiEvent::LibraryDataChanged);
                    }
                }
                Err(e) => {
                    warn!("sync of {} failed: {e:#}", server.name);
                    self.set_server_status(&server.id, Some(ServerStatus::Failed(e.to_string())));
                }
            }
        }
    }

    async fn sync_apple_server(&self, db: &Database, server: &Server, force: bool) {
        let force = force || !self.state.lock().read.contains(&server.id);
        let outcome = (|| {
            let session = apple::Session::new(&load_secret(db, &server.id)?)?;
            let (stats, playlists) = sync_apple(db, server, &session, force, &|progress| {
                self.set_progress(server, progress)
            })?;
            Ok::<_, anyhow::Error>((stats, playlists, session))
        })();
        match outcome {
            Ok((stats, playlists, session)) => {
                self.set_server_status(&server.id, None);
                let read = stats.is_some();
                if let Some(stats) = &stats {
                    self.state.lock().read.insert(server.id.clone());
                    info!("synced {}: {stats:?}", server.name);
                }

                let songs_changed =
                    stats.is_some_and(|stats| stats.added + stats.matched + stats.removed > 0);
                if songs_changed || playlists.changed {
                    self.notify(BackgroundUiEvent::LibraryDataChanged);
                }
                let artists = if read {
                    catalog::missing_artist_artwork(db)
                        .inspect_err(|e| warn!("could not find artist pictures: {e:#}"))
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                if fetch_server_covers(db, server, &session, playlists.covers, artists).await {
                    self.notify(BackgroundUiEvent::CoversChanged);
                    self.notify(BackgroundUiEvent::LibraryDataChanged);
                }
            }
            Err(e) => {
                warn!("sync of {} failed: {e:#}", server.name);
                self.set_server_status(&server.id, Some(ServerStatus::Failed(failure_text(&e))));
            }
        }
    }

    pub fn sync_all(&self, db: Database, force: bool) {
        self.sync_task(db, force).detach();
    }

    pub fn sync_task(&self, db: Database, force: bool) -> Task<()> {
        let manager = self.clone();
        self.executor
            .spawn(async move { manager.sync_servers(&db, force, None).await })
    }

    pub fn sync_one(&self, db: Database, server_id: Cuid) {
        let manager = self.clone();
        self.executor
            .spawn(async move { manager.sync_servers(&db, true, Some(&server_id)).await })
            .detach();
    }

    pub fn is_connecting(&self) -> bool {
        matches!(self.connect_status().1, ConnectStatus::Connecting)
    }

    pub fn save_server(&self, db: Database, target: Option<Cuid>, login: Login) {
        if self.is_connecting() {
            return;
        }
        self.set_connect_status(target.clone(), ConnectStatus::Connecting);
        let manager = self.clone();
        self.executor
            .spawn(async move {
                let saved = {
                    let _running = match target {
                        Some(_) => Some(manager.running.lock().await),
                        None => None,
                    };
                    match &target {
                        Some(id) => update_existing_server(&db, id, &login),
                        None => save_new_server(&db, &login),
                    }
                };
                match saved {
                    Ok(saved) => {
                        manager.notify(BackgroundUiEvent::ServerConfigChanged);
                        manager.set_connect_status(
                            target,
                            ConnectStatus::Connected {
                                secret_file: saved.secret_file,
                            },
                        );
                        manager.sync_servers(&db, false, Some(&saved.id)).await;
                    }
                    Err(e) => {
                        manager.set_connect_status(target, ConnectStatus::Failed(e.to_string()))
                    }
                }
            })
            .detach();
    }

    pub fn connect_apple(&self, db: Database, target: Option<Cuid>, login: AppleLogin) {
        if self.is_connecting() {
            return;
        }
        self.set_connect_status(target.clone(), ConnectStatus::Connecting);
        let manager = self.clone();
        self.executor
            .spawn(async move {
                let saved = {
                    let _running = match target {
                        Some(_) => Some(manager.running.lock().await),
                        None => None,
                    };
                    verify_apple_account(&db, login)
                };
                match saved {
                    Ok(id) => {
                        manager.notify(BackgroundUiEvent::ServerConfigChanged);
                        manager.set_connect_status(
                            target,
                            ConnectStatus::Connected { secret_file: None },
                        );
                        manager.sync_servers(&db, true, Some(&id)).await;
                    }
                    Err(e) => {
                        let message = match e.downcast_ref::<AppleError>() {
                            Some(AppleError::SignedOut(_)) => {
                                "apple music did not accept this login, try again".to_string()
                            }
                            _ => e.to_string(),
                        };
                        manager.set_connect_status(target, ConnectStatus::Failed(message))
                    }
                }
            })
            .detach();
    }

    pub fn push_playlist(&self, db: Database, playlist_id: Cuid, server_id: Cuid) {
        use crate::status::StatusColor;
        const STATUS_KEY: &str = "playlist.push";
        let manager = self.clone();
        self.executor
            .spawn(async move {
                let _running = manager.running.lock().await;
                let outcome = (|| {
                    let server = db
                        .get_servers()?
                        .into_iter()
                        .find(|server| server.id == server_id)
                        .context("this server was removed")?;
                    let pushed = match server.kind {
                        ServerKind::Subsonic => {
                            let client = connect_saved(&db, &server)?;
                            push_playlist(&db, &server, &client, &playlist_id)?
                        }
                        ServerKind::Apple => {
                            let session = apple::Session::new(&load_secret(&db, &server.id)?)?;
                            let storefront = session.storefront()?;
                            let source = ApplePlaylists {
                                session: &session,
                                storefront: &storefront,
                            };
                            push_playlist(&db, &server, &source, &playlist_id)?
                        }
                    };
                    Ok::<_, anyhow::Error>((server.name, pushed))
                })();
                let (text, color) = match outcome {
                    Ok((name, pushed)) if pushed.skipped == 0 => (
                        format!(
                            "Uploaded the playlist with {} songs to {name}",
                            pushed.pushed
                        ),
                        StatusColor::Accent,
                    ),
                    Ok((name, pushed)) => (
                        format!(
                            "Uploaded the playlist with {} songs to {name}, {} songs are not on it",
                            pushed.pushed, pushed.skipped
                        ),
                        StatusColor::Accent,
                    ),
                    Err(e) => (
                        format!("Could not upload the playlist: {}", failure_text(&e)),
                        StatusColor::Warning,
                    ),
                };
                crate::status::status().set(STATUS_KEY, text, None, color);
                manager.notify(BackgroundUiEvent::LibraryDataChanged);
                manager.notify(BackgroundUiEvent::ServersChanged);
                drop(_running);
                manager
                    .executor
                    .timer(std::time::Duration::from_secs(8))
                    .await;
                crate::status::status().clear(STATUS_KEY);
            })
            .detach();
    }

    pub fn report_save_failure(&self, error: &anyhow::Error) {
        self.report_failure("Could not add the song to your library", error);
    }

    pub fn suggest(&self, db: &Database, song_id: &Cuid, wanted: Option<Suggest>) {
        match catalog::suggest(db, song_id, wanted) {
            Ok(()) => self.note(
                match wanted {
                    Some(Suggest::More) => "Apple Music will suggest more like this",
                    Some(Suggest::Less) => "Apple Music will suggest less like this",
                    None => "Suggestion undone on Apple Music",
                }
                .to_string(),
                crate::status::StatusColor::Accent,
            ),
            Err(e) => self.report_failure("Could not tell Apple Music", &e),
        }
    }

    pub fn report_failure(&self, what: &str, error: &anyhow::Error) {
        warn!("{what}: {error:#}");
        self.note(
            format!("{what}: {}", failure_text(error)),
            crate::status::StatusColor::Warning,
        );
    }

    pub fn note(&self, text: String, color: crate::status::StatusColor) {
        const STATUS_KEY: &str = "library.save";
        crate::status::status().set(STATUS_KEY, text, None, color);
        let executor = self.executor.clone();
        self.executor
            .spawn(async move {
                executor.timer(std::time::Duration::from_secs(8)).await;
                crate::status::status().clear(STATUS_KEY);
            })
            .detach();
    }

    pub fn remove_server(&self, db: Database, server_id: Cuid) {
        self.state.lock().removing.insert(server_id.clone());
        let manager = self.clone();
        self.executor
            .spawn(async move {
                let downloads = db.download_files_for_server(&server_id).unwrap_or_default();
                #[cfg(apple_playback)]
                let apple_source = db.get_servers().is_ok_and(|servers| {
                    servers
                        .iter()
                        .any(|server| server.id == server_id && server.kind == ServerKind::Apple)
                });
                match db.remove_server(&server_id) {
                    Ok(removal) => {
                        crate::data::downloads::delete_files(&downloads);
                        crate::data::streaming::forget_client(&server_id);
                        catalog::forget(&server_id);
                        info!(
                            "removed server, {} songs only it held, {} moved to another copy",
                            removal.removed,
                            removal.remapped.len()
                        );
                        if let Err(e) = delete_secret(&db, &server_id) {
                            warn!("could not delete the saved login: {e}");
                        }

                        let _ = delete_secret(&db, &playback_secret_id(&server_id));
                        #[cfg(apple_playback)]
                        if apple_source {
                            crate::data::apple_stream::sign_out(&db);
                        }
                        manager.set_server_status(&server_id, None);
                        manager.notify(BackgroundUiEvent::ServerConfigChanged);
                        manager.notify(BackgroundUiEvent::SongsReplaced(Arc::new(removal)));
                        manager.notify(BackgroundUiEvent::LibraryDataChanged);
                    }
                    Err(e) => {
                        warn!("could not remove the server: {e:#}");
                        manager.state.lock().removing.remove(&server_id);
                        manager.set_server_status(
                            &server_id,
                            Some(ServerStatus::Failed(e.to_string())),
                        );
                    }
                }
            })
            .detach();
    }
}

struct Saved {
    id: Cuid,
    secret_file: Option<PathBuf>,
}

fn sign_in(login: &Login) -> Result<(Client, &str)> {
    let api_key = login.api_key.trim();
    if !api_key.is_empty() {
        let client = Client::connect(&login.url, AuthKind::ApiKey, "", api_key)?;
        return Ok((client, api_key));
    }
    let username = login.username.trim();
    if username.is_empty() || login.password.is_empty() {
        bail!("enter a username and password, or an api key");
    }
    let client = Client::connect_with_password(
        &login.url,
        username,
        &login.password,
        login.allow_plain_password,
    )?;
    Ok((client, login.password.as_str()))
}

fn account_name<'a>(client: &Client, login: &'a Login) -> Option<&'a str> {
    (client.auth() != AuthKind::ApiKey).then_some(login.username.trim())
}

fn display_name(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_else(|| url.to_string())
}

fn ensure_not_added(
    db: &Database,
    target: Option<&Cuid>,
    url: &str,
    username: Option<&str>,
) -> Result<()> {
    let duplicate = username.is_some()
        && db.get_servers()?.iter().any(|server| {
            Some(&server.id) != target
                && server.url == url
                && server.username.as_deref() == username
        });
    if duplicate {
        bail!("this server is already added");
    }
    Ok(())
}

fn chosen_name(login: &Login, url: &str) -> String {
    let name = login.name.trim();
    if name.is_empty() {
        display_name(url)
    } else {
        name.to_string()
    }
}

pub fn load_server_config(config: &mut Config, db: &Database) -> bool {
    if config.parse_warning().is_some() {
        return false;
    }
    let entries: Vec<ServerEntry> = config
        .get()
        .servers
        .opensubsonic
        .iter()
        .cloned()
        .map(|mut entry| {
            if let Ok(url) = normalize_url(&entry.url) {
                entry.url = url;
            }
            if entry.name.trim().is_empty() {
                entry.name = display_name(&entry.url);
            }
            entry.username = entry.username.filter(|name| !name.is_empty());
            entry
        })
        .collect();
    if let Err(e) = db.apply_server_entries(&entries) {
        warn!("could not read the servers from the config file: {e:#}");
        return false;
    }
    save_server_config(config, db)
}

pub fn save_server_config(config: &mut Config, db: &Database) -> bool {
    if config.parse_warning().is_some() {
        return false;
    }
    let mut changed = false;
    let outcome = (|| -> Result<()> {
        let entries = db.server_entries()?;
        if config.get().servers.opensubsonic != entries {
            changed = true;
            config.set(|settings| settings.servers.opensubsonic = entries);
            config.save()?;
        }
        db.mark_servers_written()
    })();
    if let Err(e) = outcome {
        warn!("could not write the servers to the config file: {e:#}");
    }
    changed
}

fn save_new_server(db: &Database, login: &Login) -> Result<Saved> {
    let (client, secret) = sign_in(login)?;
    let username = account_name(&client, login);
    ensure_not_added(db, None, client.url(), username)?;
    let id = db
        .offline_server_id(client.url(), username)?
        .unwrap_or_else(Cuid::new);
    let secret_file = store_secret(db, &id, secret)?;
    if let Err(e) = db.add_server(
        &id,
        &chosen_name(login, client.url()),
        client.url(),
        username,
        client.auth().as_str(),
    ) {
        delete_secret(db, &id)?;
        return Err(e);
    }
    Ok(Saved { id, secret_file })
}

fn verify_apple_account(db: &Database, login: AppleLogin) -> Result<Cuid> {
    match login {
        AppleLogin::MusicToken(token) => {
            let token = token.trim();
            if token.is_empty() {
                bail!("paste your music token first");
            }
            apple::Session::new(token)?.storefront()?;
            let server_id = save_apple_account(db, token)?;
            clear_playback_account(db, &server_id)?;
            Ok(server_id)
        }
        AppleLogin::Account { apple_id, password } => {
            let apple_id = apple_id.trim();
            let password = playback_password(db, apple_id, password)?;
            let token = apple_account_token(db, apple_id, &password)?;
            apple::Session::new(&token)?.storefront()?;
            let server_id = save_apple_account(db, &token)?;
            store_secret(db, &playback_secret_id(&server_id), &password)?;
            db.set_server_username(&server_id, Some(apple_id))?;
            Ok(server_id)
        }
    }
}

fn playback_password(db: &Database, apple_id: &str, password: String) -> Result<String> {
    if apple_id.is_empty() {
        bail!("enter your email");
    }
    if !password.is_empty() {
        return Ok(password);
    }
    let saved = db.get_servers()?.into_iter().find(|server| {
        server.kind == ServerKind::Apple && server.username.as_deref() == Some(apple_id)
    });
    let server = saved.context("enter your password")?;
    load_secret(db, &playback_secret_id(&server.id)).context("enter your password")
}

#[cfg(apple_playback)]
fn apple_account_token(db: &Database, apple_id: &str, password: &str) -> Result<String> {
    crate::data::apple_stream::sign_in(db, apple_id, password)
}

#[cfg(not(apple_playback))]
fn apple_account_token(_: &Database, _: &str, _: &str) -> Result<String> {
    bail!("signing in with an email is not available on this device, use a music token")
}

fn clear_playback_account(db: &Database, server_id: &Cuid) -> Result<()> {
    let _ = delete_secret(db, &playback_secret_id(server_id));
    db.set_server_username(server_id, None)?;
    #[cfg(apple_playback)]
    crate::data::apple_stream::sign_out(db);
    Ok(())
}

pub fn save_apple_account(db: &Database, music_token: &str) -> Result<Cuid> {
    let existing = db
        .get_servers()?
        .into_iter()
        .find(|server| server.kind == ServerKind::Apple);
    if let Some(server) = existing {
        store_secret(db, &server.id, music_token)?;
        catalog::forget(&server.id);
        return Ok(server.id);
    }
    let id = Cuid::new();
    store_secret(db, &id, music_token)?;
    if let Err(e) = db.add_apple_server(&id, APPLE_NAME, None) {
        delete_secret(db, &id)?;
        return Err(e);
    }
    Ok(id)
}

fn with_saved_secret(server: &Server, secret: String, login: &Login) -> Result<Login> {
    let mut filled = Login {
        name: login.name.clone(),
        url: login.url.clone(),
        username: login.username.clone(),
        password: String::new(),
        api_key: String::new(),
        allow_plain_password: login.allow_plain_password,
    };
    if server.auth == AuthKind::ApiKey.as_str() {
        if !login.username.trim().is_empty() {
            bail!("enter a password to sign in with a username");
        }
        filled.api_key = secret;
    } else {
        if login.username.trim() != server.username.as_deref().unwrap_or_default() {
            bail!("enter the password again to sign in as another user");
        }
        filled.password = secret;
    }
    Ok(filled)
}

fn only_renamed(server: &Server, login: &Login) -> bool {
    login.password.is_empty()
        && login.api_key.trim().is_empty()
        && server.username.as_deref().unwrap_or_default() == login.username.trim()
        && (server.auth == AuthKind::Password.as_str()) == login.allow_plain_password
}

fn update_existing_server(db: &Database, id: &Cuid, login: &Login) -> Result<Saved> {
    let server = db
        .get_servers()?
        .into_iter()
        .find(|server| &server.id == id)
        .context("this server was removed")?;
    ensure_subsonic(&server)?;
    if normalize_url(&login.url)? != server.url {
        bail!("to use another address, remove this server and add it again");
    }
    if only_renamed(&server, login) {
        db.rename_server(id, &chosen_name(login, &server.url))?;
        return Ok(Saved {
            id: id.clone(),
            secret_file: None,
        });
    }
    let keeps_secret = login.password.is_empty() && login.api_key.trim().is_empty();
    let filled;
    let login = if keeps_secret {
        filled = with_saved_secret(&server, load_secret(db, id)?, login)?;
        &filled
    } else {
        login
    };
    let (client, secret) = sign_in(login)?;
    let username = account_name(&client, login);
    ensure_not_added(db, Some(id), client.url(), username)?;
    let previous = (!keeps_secret).then(|| load_secret(db, id).ok()).flatten();
    let secret_file = if keeps_secret {
        None
    } else {
        store_secret(db, id, secret)?
    };
    if let Err(e) = db.update_server(
        id,
        &chosen_name(login, client.url()),
        username,
        client.auth().as_str(),
    ) {
        if let Some(previous) = previous {
            let _ = store_secret(db, id, &previous);
        }
        return Err(e);
    }
    Ok(Saved {
        id: id.clone(),
        secret_file,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vleer_apple::mock::MockServer;

    #[test]
    fn file_secrets_leave_the_file_only_once_stored_securely() {
        let path = std::env::temp_dir().join(format!("vleer_move_{}.toml", std::process::id()));
        let secrets = BTreeMap::from([
            ("good".to_string(), "one".to_string()),
            ("bad".to_string(), "two".to_string()),
        ]);
        write_secret_file(&path, &secrets).unwrap();

        move_secrets(&path, |id, _| {
            (id == "good")
                .then_some(())
                .ok_or_else(|| "locked".to_string())
        })
        .unwrap();
        assert_eq!(
            read_secret_file(&path).unwrap(),
            BTreeMap::from([("bad".to_string(), "two".to_string())])
        );

        move_secrets(&path, |_, _| Ok(())).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn the_fallback_secret_file_is_private_and_removed_when_empty() {
        let path = std::env::temp_dir().join(format!("vleer_secrets_{}.toml", std::process::id()));
        let secrets = BTreeMap::from([("id".to_string(), "pa\"ss".to_string())]);
        write_secret_file(&path, &secrets).unwrap();
        assert_eq!(read_secret_file(&path).unwrap(), secrets);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        write_secret_file(&path, &BTreeMap::new()).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn a_saved_login_is_only_filled_in_for_the_same_account_kind() {
        let server = Server {
            id: Cuid::new(),
            name: "music".into(),
            url: "https://music.example.com".into(),
            username: Some("me".into()),
            auth: "token".into(),
            priority: 0,
            sync_marker: None,
            last_synced: None,
            song_count: 0,
            scrobbles: false,
            kind: crate::data::models::ServerKind::Subsonic,
        };
        let login = |username: &str| Login {
            name: String::new(),
            url: "music.example.com".into(),
            username: username.into(),
            password: String::new(),
            api_key: String::new(),
            allow_plain_password: false,
        };

        let filled = with_saved_secret(&server, "pw".into(), &login("me")).unwrap();
        assert_eq!(filled.password, "pw");
        assert!(filled.api_key.is_empty());
        assert!(only_renamed(&server, &login("me")));
        assert!(!only_renamed(&server, &login("someone else")));
        let mut with_key = server.clone();
        with_key.auth = "apikey".into();
        assert!(with_saved_secret(&with_key, "key".into(), &login("me")).is_err());
        assert_eq!(
            with_saved_secret(&with_key, "key".into(), &login(""))
                .unwrap()
                .api_key,
            "key"
        );
    }

    fn playlist_server(
        entries: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    ) -> crate::data::subsonic::mock::MockServer {
        use crate::data::subsonic::mock::{MockServer, failed, ok, param};
        MockServer::start(move |endpoint, query| match endpoint {
            "getOpenSubsonicExtensions" => failed(0),
            "ping" => ok(""),
            "getPlaylists" => {
                ok(r#""playlists":{"playlist":[{"id":"p1","name":"Road trip","owner":"me"}]}"#)
            }
            "getPlaylist" => {
                let list: Vec<String> = entries
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|id| format!(r#"{{"id":"{id}"}}"#))
                    .collect();
                ok(&format!(
                    r#""playlist":{{"id":"p1","entry":[{}]}}"#,
                    list.join(",")
                ))
            }
            "updatePlaylist" => {
                let mut list = entries.lock().unwrap();
                let mut remove: Vec<usize> = query
                    .split('&')
                    .filter_map(|pair| pair.strip_prefix("songIndexToRemove="))
                    .filter_map(|index| index.parse().ok())
                    .collect();
                remove.sort_unstable_by(|a, b| b.cmp(a));
                for index in remove {
                    list.remove(index);
                }
                list.extend(
                    query
                        .split('&')
                        .filter_map(|pair| pair.strip_prefix("songIdToAdd="))
                        .map(str::to_string),
                );
                let _ = param(query, "playlistId");
                ok("")
            }
            _ => failed(70),
        })
    }

    #[test]
    fn playlists_are_imported_and_changes_travel_both_ways() {
        use crate::data::models::RemoteSong;
        let dir = std::env::temp_dir().join(format!("vleer_playlist_sync_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::new(&dir.join("library.db")).unwrap();
        let entries = std::sync::Arc::new(std::sync::Mutex::new(vec![
            "s1".to_string(),
            "s2".to_string(),
        ]));
        let mock = playlist_server(entries.clone());
        let client = Client::connect(&mock.url, AuthKind::Token, "me", "pw").unwrap();

        let id = Cuid::new();
        db.add_server(&id, "mock", client.url(), Some("me"), "token")
            .unwrap();
        let song = |remote: &str, title: &str| RemoteSong {
            id: remote.into(),
            title: title.into(),
            artists: vec!["Ellis".into()],
            album: Some("Dawn".into()),
            duration: 100_000 + remote.len() as i32 * 7_000 + title.len() as i32 * 1_000,
            ..Default::default()
        };
        let listing: Vec<RemoteSong> = ["s1", "s2", "s3", "s4"]
            .iter()
            .map(|id| song(id, &format!("Song number {id}")))
            .collect();
        db.apply_server_listing(&id, &listing, true, Some("m"), None)
            .unwrap();
        let server = db.get_servers().unwrap().remove(0);
        let own = Cuid::new();
        db.upsert_playlist(&own, "Road trip", None, false).unwrap();

        assert!(sync_playlists(&db, &server, &client).unwrap().changed);
        let playlists = db.get_playlists("", 0, 10).unwrap();
        assert_eq!(playlists.len(), 2, "same name stays a separate playlist");
        let (source, local, _) = db.synced_playlists(&id).unwrap().remove("p1").unwrap();
        assert_ne!(local, own);
        assert_eq!(db.playlist_songs_in_order(&local).unwrap().len(), 2);

        let map = db.server_song_map(&id).unwrap();
        db.add_playlist_song(&local, &map.remote_to_local["s3"])
            .unwrap();
        let first = db.get_playlist_songs(&local).unwrap().remove(0);
        db.delete_playlist_entry(&first.id).unwrap();
        entries.lock().unwrap().push("s4".into());

        assert!(sync_playlists(&db, &server, &client).unwrap().changed);

        assert_eq!(*entries.lock().unwrap(), ["s2", "s4", "s3"]);
        let mut local_remote: Vec<String> = db
            .playlist_songs_in_order(&local)
            .unwrap()
            .iter()
            .map(|song| map.local_to_remote[song][0].clone())
            .collect();
        local_remote.sort();
        assert_eq!(local_remote, ["s2", "s3", "s4"]);
        assert_eq!(db.playlist_base(&source).unwrap().len(), 3);
        assert!(
            !sync_playlists(&db, &server, &client).unwrap().changed,
            "nothing left to do"
        );

        entries.lock().unwrap().clear();
        assert!(sync_playlists(&db, &server, &client).unwrap().changed);
        assert_eq!(db.playlist_songs_in_order(&local).unwrap().len(), 0);
        assert_eq!(db.get_playlist_songs(&own).unwrap().len(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_delta_capable_server_syncs_full_once_then_only_changes() {
        use crate::data::subsonic::mock::{MockServer, failed, ok, param};
        use serde_json::{Value, json};

        struct State {
            songs: Vec<Value>,
            changes: Vec<(i64, String, bool)>,
        }
        let song_json = |id: &str, title: &str| {
            json!({
                "id": id, "title": title, "artist": "Ellis", "album": "Dawn",
                "albumId": "al1", "duration": 100, "suffix": "flac", "bitRate": 900
            })
        };
        let state = std::sync::Arc::new(std::sync::Mutex::new(State {
            songs: vec![song_json("s1", "One"), song_json("s2", "Two")],
            changes: vec![(1, "s1".into(), false), (2, "s2".into(), false)],
        }));
        let shared = state.clone();
        let mock = MockServer::start(move |endpoint, query| {
            let state = shared.lock().unwrap();
            match endpoint {
                "getOpenSubsonicExtensions" => {
                    ok(r#""openSubsonicExtensions":[{"name":"juuzSync","versions":[1]}]"#)
                }
                "ping" => ok(r#""openSubsonic":true"#),
                "getScanStatus" => ok(r#""scanStatus":{"scanning":false}"#),
                "getIndexes" => ok(r#""indexes":{}"#),
                "search3" => {
                    let songs = if param(query, "songCount").is_some_and(|c| c != "0")
                        && param(query, "songOffset") == Some("0")
                    {
                        serde_json::to_string(&state.songs).unwrap()
                    } else {
                        "[]".into()
                    };
                    ok(&format!(r#""searchResult3":{{"song":{songs},"album":[]}}"#))
                }
                "juuzSync" => {
                    let since: i64 = param(query, "since")
                        .and_then(|since| since.parse().ok())
                        .unwrap_or(0);
                    let token = state
                        .changes
                        .iter()
                        .map(|(seq, _, _)| *seq)
                        .max()
                        .unwrap_or(0);
                    let mut deleted = Vec::new();
                    let mut changed = Vec::new();
                    for (_, id, is_deleted) in
                        state.changes.iter().filter(|(seq, _, _)| *seq > since)
                    {
                        if *is_deleted {
                            deleted.push(json!(id));
                        } else if let Some(song) =
                            state.songs.iter().find(|song| song["id"] == json!(id))
                        {
                            changed.push(song.clone());
                        }
                    }
                    ok(&format!(
                        r#""juuzSync":{{"syncToken":{token},"songs":{},"deleted":{}}}"#,
                        serde_json::to_string(&changed).unwrap(),
                        serde_json::to_string(&deleted).unwrap()
                    ))
                }
                _ => failed(70),
            }
        });
        let dir = std::env::temp_dir().join(format!("vleer_delta_sync_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::new(&dir.join("library.db")).unwrap();
        let client = Client::connect(&mock.url, AuthKind::Token, "me", "pw").unwrap();
        let id = Cuid::new();
        db.add_server(&id, "mock", client.url(), Some("me"), "token")
            .unwrap();

        let server = db.get_servers().unwrap().remove(0);
        let stats = sync_with_client(&db, &server, &client, false, &|_| {})
            .unwrap()
            .expect("first sync is a full listing");
        assert_eq!(stats.added, 2);
        let server = db.get_servers().unwrap().remove(0);
        assert!(
            server
                .sync_marker
                .as_deref()
                .is_some_and(|marker| marker.starts_with("juuzsync:2#")),
            "full sync records the delta position: {:?}",
            server.sync_marker
        );

        assert!(
            sync_with_client(&db, &server, &client, false, &|_| {})
                .unwrap()
                .is_none(),
            "unchanged token means no work"
        );

        {
            let mut state = state.lock().unwrap();
            state.songs.retain(|song| song["id"] != json!("s2"));
            state.songs.push(song_json("s3", "Three"));
            state.changes.push((3, "s2".into(), true));
            state.changes.push((4, "s3".into(), false));
        }
        let stats = sync_with_client(&db, &server, &client, false, &|_| {})
            .unwrap()
            .expect("a change triggers a delta sync");
        assert_eq!(stats.added, 1);
        assert_eq!(stats.removed, 1);
        let map = db.server_song_map(&id).unwrap();
        assert!(!map.remote_to_local.contains_key("s2"));
        assert!(map.remote_to_local.contains_key("s3"));
        let server = db.get_servers().unwrap().remove(0);
        assert!(
            server
                .sync_marker
                .as_deref()
                .is_some_and(|marker| marker.starts_with("juuzsync:4#"))
        );
        assert!(
            sync_with_client(&db, &server, &client, false, &|_| {})
                .unwrap()
                .is_none()
        );
        let search_requests = mock
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.contains("search3"))
            .count();
        assert_eq!(search_requests, 3, "only the first sync lists everything");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[ignore]
    fn live_servers_sync_into_a_scratch_library() {
        let source = dirs::data_dir().unwrap().join("vleer");
        let dir = std::env::temp_dir().join(format!("vleer_live_sync_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["library.db", "library.db-wal", "library.db-shm"] {
            let path = source.join(name);
            if path.exists() {
                std::fs::copy(path, dir.join(name)).unwrap();
            }
        }
        let db = Database::new(&dir.join("library.db")).unwrap();
        let servers = db.get_servers().unwrap();
        let mut tested = 0;
        for server in servers {
            if !server.url.contains("pandadev.net") {
                continue;
            }
            tested += 1;
            let auth = AuthKind::parse(&server.auth).unwrap();
            let secret = load_secret(&db, &server.id).unwrap();
            let client = Client::connect(
                &server.url,
                auth,
                server.username.as_deref().unwrap_or_default(),
                &secret,
            )
            .unwrap();
            eprintln!(
                "{}: open_subsonic={} juuzSync={}",
                server.name,
                client.info.open_subsonic,
                client.info.supports("juuzSync")
            );
            let stats = sync_with_client(&db, &server, &client, true, &|progress| {
                eprintln!(
                    "  {}: {} ({:?})",
                    progress.stage, progress.songs, progress.total
                );
            })
            .unwrap()
            .expect("forced sync lists everything");
            eprintln!(
                "{}: added={} matched={} updated={} removed={}",
                server.name, stats.added, stats.matched, stats.updated, stats.removed
            );
            let server = db
                .get_servers()
                .unwrap()
                .into_iter()
                .find(|saved| saved.id == server.id)
                .unwrap();
            assert!(
                sync_with_client(&db, &server, &client, false, &|_| {})
                    .unwrap()
                    .is_none(),
                "{}: an unchanged library is skipped",
                server.name
            );
        }
        assert_eq!(tested, 2, "both live servers are configured");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn seeded(name: &str) -> (Database, Cuid, std::path::PathBuf) {
        use crate::data::models::RemoteSong;
        let dir = std::env::temp_dir().join(format!("vleer_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::new(&dir.join("library.db")).unwrap();
        let id = Cuid::new();
        db.add_server(&id, "mock", "http://localhost", Some("me"), "token")
            .unwrap();
        let songs: Vec<RemoteSong> = ["s1", "s2", "s3"]
            .iter()
            .map(|remote| RemoteSong {
                id: remote.to_string(),
                title: format!("Song number {remote}"),
                artists: vec!["Ellis".into()],
                album: Some("Dawn".into()),
                duration: 100_000 + remote.len() as i32 * 9_000 + remote.as_bytes()[1] as i32 * 700,
                ..Default::default()
            })
            .collect();
        db.apply_server_listing(&id, &songs, true, Some("m"), None)
            .unwrap();
        (db, id, dir)
    }

    #[test]
    fn a_local_playlist_can_be_pushed_and_then_syncs_without_being_imported_twice() {
        use crate::data::subsonic::mock::{MockServer, failed, ok};
        let (db, id, dir) = seeded("push_playlist");
        let created: std::sync::Arc<std::sync::Mutex<Option<Vec<String>>>> = Default::default();
        let state = created.clone();
        let mock = MockServer::start(move |endpoint, query| {
            let mut list = state.lock().unwrap();
            let songs_in = |query: &str| -> Vec<String> {
                query
                    .split('&')
                    .filter_map(|pair| pair.strip_prefix("songId="))
                    .map(str::to_string)
                    .collect()
            };
            match endpoint {
                "getOpenSubsonicExtensions" => failed(0),
                "ping" => ok(""),
                "createPlaylist" => {
                    *list = Some(songs_in(query));
                    ok(r#""playlist":{"id":"new1"}"#)
                }
                "getPlaylists" => match &*list {
                    Some(songs) => ok(&format!(
                        r#""playlists":{{"playlist":[{{"id":"new1","name":"Mine","owner":"me","songCount":{}}}]}}"#,
                        songs.len()
                    )),
                    None => ok(r#""playlists":{}"#),
                },
                "getPlaylist" => {
                    let entries: Vec<String> = list
                        .iter()
                        .flatten()
                        .map(|song| format!(r#"{{"id":"{song}"}}"#))
                        .collect();
                    ok(&format!(
                        r#""playlist":{{"id":"new1","entry":[{}]}}"#,
                        entries.join(",")
                    ))
                }
                _ => failed(70),
            }
        });
        let client = Client::connect(&mock.url, AuthKind::Token, "me", "pw").unwrap();
        let server = db.get_servers().unwrap().remove(0);
        let map = db.server_song_map(&id).unwrap();
        let playlist = Cuid::new();
        db.upsert_playlist(&playlist, "Mine", None, false).unwrap();
        for remote in ["s1", "s3"] {
            db.add_playlist_song(&playlist, &map.remote_to_local[remote])
                .unwrap();
        }

        let pushed = push_playlist(&db, &server, &client, &playlist).unwrap();

        assert_eq!((pushed.pushed, pushed.skipped), (2, 0));
        assert_eq!(
            *created.lock().unwrap(),
            Some(vec!["s1".into(), "s3".into()])
        );
        assert_eq!(
            db.playlist_server_ids(&playlist).unwrap(),
            std::slice::from_ref(&id)
        );
        assert!(push_playlist(&db, &server, &client, &playlist).is_err());
        assert!(!sync_playlists(&db, &server, &client).unwrap().changed);
        assert_eq!(db.get_playlists("", 0, 10).unwrap().len(), 1);

        db.stop_syncing_playlist(&playlist, &id).unwrap();
        assert!(db.playlist_server_ids(&playlist).unwrap().is_empty());
        sync_playlists(&db, &server, &client).unwrap();
        assert_eq!(
            db.get_playlists("", 0, 10).unwrap().len(),
            1,
            "a playlist that stopped syncing is not imported back"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_local_song_with_two_server_ids_keeps_the_one_the_playlist_uses() {
        let (db, id, dir) = seeded("two_ids");
        let map = db.server_song_map(&id).unwrap();
        let song = map.remote_to_local["s1"].clone();
        let mut doubled = crate::data::db::ServerSongMap::default();
        doubled
            .local_to_remote
            .insert(song.clone(), vec!["old".into(), "new".into()]);

        let chosen = remote_ids_for_local(
            &[song.clone(), song.clone()],
            &doubled,
            &["new".to_string()],
            &["old".to_string()],
        );

        assert_eq!(chosen, ["new", "old"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn removing_a_song_from_the_library_does_not_remove_it_from_the_server_playlist() {
        let (db, id, dir) = seeded("deleted_song");
        let entries = std::sync::Arc::new(std::sync::Mutex::new(vec![
            "s1".to_string(),
            "s2".to_string(),
        ]));
        let mock = playlist_server(entries.clone());
        let client = Client::connect(&mock.url, AuthKind::Token, "me", "pw").unwrap();
        let server = db.get_servers().unwrap().remove(0);
        sync_playlists(&db, &server, &client).unwrap();

        let map = db.server_song_map(&id).unwrap();
        db.delete_song(&map.remote_to_local["s1"]).unwrap();
        let again: Vec<crate::data::models::RemoteSong> = ["s1", "s2", "s3"]
            .iter()
            .map(|remote| crate::data::models::RemoteSong {
                id: remote.to_string(),
                title: format!("Song number {remote}"),
                artists: vec!["Ellis".into()],
                album: Some("Dawn".into()),
                duration: 100_000 + remote.len() as i32 * 9_000 + remote.as_bytes()[1] as i32 * 700,
                ..Default::default()
            })
            .collect();
        db.apply_server_listing(&id, &again, true, Some("m2"), None)
            .unwrap();
        sync_playlists(&db, &server, &client).unwrap();

        assert_eq!(*entries.lock().unwrap(), ["s1", "s2"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_playlist_deleted_locally_is_not_imported_again() {
        let (db, id, dir) = seeded("deleted_playlist");
        let entries = std::sync::Arc::new(std::sync::Mutex::new(vec!["s1".to_string()]));
        let mock = playlist_server(entries.clone());
        let client = Client::connect(&mock.url, AuthKind::Token, "me", "pw").unwrap();
        let server = db.get_servers().unwrap().remove(0);
        sync_playlists(&db, &server, &client).unwrap();
        let (_, local, _) = db.synced_playlists(&id).unwrap().remove("p1").unwrap();

        db.delete_playlist(&local).unwrap();
        let outcome = sync_playlists(&db, &server, &client).unwrap();

        assert!(!outcome.changed);
        assert_eq!(db.get_playlists("", 0, 10).unwrap().len(), 0);
        assert_eq!(db.synced_playlists(&id).unwrap().len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_reply_with_fewer_songs_than_announced_is_not_acted_on() {
        use crate::data::subsonic::mock::{MockServer, failed, ok};
        let (db, id, dir) = seeded("partial_reply");
        let mock = MockServer::start(|endpoint, _| match endpoint {
            "getOpenSubsonicExtensions" => failed(0),
            "ping" => ok(""),
            "getPlaylists" => ok(
                r#""playlists":{"playlist":[{"id":"p1","name":"Mix","owner":"me","songCount":3}]}"#,
            ),
            "getPlaylist" => ok(r#""playlist":{"id":"p1","entry":[{"id":"s1"}]}"#),
            _ => failed(70),
        });
        let client = Client::connect(&mock.url, AuthKind::Token, "me", "pw").unwrap();
        let server = db.get_servers().unwrap().remove(0);

        let outcome = sync_playlists(&db, &server, &client).unwrap();

        assert!(!outcome.changed);
        assert!(db.synced_playlists(&id).unwrap().is_empty());
        assert_eq!(db.get_playlists("", 0, 10).unwrap().len(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_api_key_login_learns_its_username_for_playlist_ownership() {
        use crate::data::subsonic::mock::{MockServer, failed, ok};
        let mock = MockServer::start(|endpoint, _| match endpoint {
            "getOpenSubsonicExtensions" => ok(
                r#""openSubsonic":true,"openSubsonicExtensions":[{"name":"apiKeyAuthentication","versions":[1]}]"#,
            ),
            "ping" => ok(r#""openSubsonic":true"#),
            "tokenInfo" => ok(r#""tokenInfo":{"username":"alice"}"#),
            _ => failed(70),
        });

        let client = Client::connect(&mock.url, AuthKind::ApiKey, "", "key").unwrap();

        assert_eq!(client.username(), Some("alice"));
    }

    #[test]
    fn favorites_travel_both_ways_and_survive_a_failed_push() {
        use crate::data::subsonic::mock::{MockServer, failed, ok, param};
        let (db, id, dir) = seeded("favorites");
        let starred = std::sync::Arc::new(std::sync::Mutex::new(vec!["s2".to_string()]));
        let state = starred.clone();
        let mock = MockServer::start(move |endpoint, query| match endpoint {
            "getOpenSubsonicExtensions" => failed(0),
            "ping" => ok(""),
            "getStarred2" => {
                let songs: Vec<String> = state
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|id| format!(r#"{{"id":"{id}"}}"#))
                    .collect();
                ok(&format!(r#""starred2":{{"song":[{}]}}"#, songs.join(",")))
            }
            "star" | "unstar" => {
                let ids: Vec<String> = query
                    .split('&')
                    .filter_map(|pair| pair.strip_prefix("id="))
                    .map(str::to_string)
                    .collect();
                let mut list = state.lock().unwrap();
                if endpoint == "star" {
                    list.extend(ids);
                } else {
                    list.retain(|id| !ids.contains(id));
                }
                let _ = param(query, "u");
                ok("")
            }
            _ => failed(70),
        });
        let client = Client::connect(&mock.url, AuthKind::Token, "me", "pw").unwrap();
        let server = db.get_servers().unwrap().remove(0);
        let map = db.server_song_map(&id).unwrap();
        let favorite = |remote: &str| {
            db.get_song(&map.remote_to_local[remote])
                .unwrap()
                .unwrap()
                .favorite
        };
        db.set_favorite::<crate::data::models::Song>(&map.remote_to_local["s1"], true)
            .unwrap();

        assert!(sync_favorites(&db, &server, &client).unwrap());

        assert!(favorite("s1") && favorite("s2") && !favorite("s3"));
        let mut now = starred.lock().unwrap().clone();
        now.sort();
        assert_eq!(now, ["s1", "s2"]);

        db.set_favorite::<crate::data::models::Song>(&map.remote_to_local["s2"], false)
            .unwrap();
        starred.lock().unwrap().push("s3".into());
        assert!(sync_favorites(&db, &server, &client).unwrap());
        assert!(favorite("s3") && !favorite("s2"));
        let mut now = starred.lock().unwrap().clone();
        now.sort();
        assert_eq!(now, ["s1", "s3"]);
        assert!(!sync_favorites(&db, &server, &client).unwrap(), "settled");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn apple_library(target: &str) -> (u16, String) {
        let song = |id: &str, name: &str, track: u32| {
            format!(
                r#"{{"id":"{id}","type":"library-songs","attributes":{{"name":"{name}",
                    "albumName":"Paper Boats","artistName":"Nia Vale",
                    "durationInMillis":{},"trackNumber":{track}}}}}"#,
                150_000 + track * 10_000
            )
        };
        let body = match target.split('?').next().unwrap_or_default() {
            "/v1/me/storefront" => r#"{"data":[{"id":"ch"}]}"#.to_string(),
            "/v1/me/library/songs" => format!(
                r#"{{"data":[{},{}],"meta":{{"total":2}}}}"#,
                song("i.one", "Harbor", 1),
                song("i.two", "Tide", 2)
            ),
            "/v1/me/library/recently-added" => r#"{"data":[{"id":"l.boats"}]}"#.to_string(),
            "/v1/me/library/playlists" => {
                r#"{"data":[{"id":"p.mix","attributes":{"name":"Morning"}}]}"#.to_string()
            }
            "/v1/me/library/playlists/p.mix/tracks" => {
                r#"{"data":[{"id":"i.two"},{"id":"i.one"}]}"#.to_string()
            }
            _ => return (404, String::new()),
        };
        (200, body)
    }

    #[test]
    fn apple_playlists_take_the_name_apple_sends_now() {
        let (db, dir) = temp_library("apple_rename");
        let renamed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let now = renamed.clone();
        let mock = MockServer::start(move |target| {
            let (status, body) = apple_library(target);
            if now.load(std::sync::atomic::Ordering::SeqCst) {
                (status, body.replace("Morning", "Daybreak"))
            } else {
                (status, body)
            }
        });
        let session = apple::Session::with_base(&mock.url, "dev", "music");
        let id = Cuid::new();
        db.add_apple_server(&id, APPLE_NAME, None).unwrap();
        let sync = || {
            let server = db.get_servers().unwrap().remove(0);
            sync_apple(&db, &server, &session, false, &|_| {})
                .unwrap()
                .1
        };
        let names = || {
            let server = db.get_servers().unwrap().remove(0);
            let linked = db.synced_playlists(&server.id).unwrap();
            let playlist = db.get_playlist(&linked["p.mix"].1).unwrap().unwrap();
            playlist.name
        };

        sync();
        assert_eq!(names(), "Morning");
        renamed.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(sync().changed);
        assert_eq!(names(), "Daybreak");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn temp_library(name: &str) -> (Database, PathBuf) {
        let dir = std::env::temp_dir().join(format!("vleer_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (Database::new(&dir.join("library.db")).unwrap(), dir)
    }

    #[test]
    fn an_apple_library_and_its_playlists_sync_without_duplicates() {
        let (db, dir) = temp_library("apple_sync");
        let mock = MockServer::start(apple_library);
        let session = apple::Session::with_base(&mock.url, "dev", "music");
        let id = Cuid::new();
        db.add_apple_server(&id, APPLE_NAME, None).unwrap();

        for round in 0..2 {
            let server = db.get_servers().unwrap().remove(0);
            let stages = std::cell::RefCell::new(Vec::new());
            let (stats, playlists) = sync_apple(&db, &server, &session, false, &|progress| {
                stages.borrow_mut().push(progress.stage)
            })
            .unwrap();

            assert_eq!(playlists.changed, round == 0);
            if round == 0 {
                let stats = stats.unwrap();
                assert_eq!((stats.added, stats.removed), (2, 0));
                assert_eq!(
                    *stages.borrow(),
                    ["Downloading the song list", "Matching songs", "Saving"]
                );
            } else {
                assert!(stats.is_none());
                assert!(stages.borrow().is_empty());
            }
            let server = db.get_servers().unwrap().remove(0);
            assert_eq!(server.song_count, 2);
            assert_eq!(server.sync_marker.as_deref(), Some("library:2:l.boats"));
            assert_eq!(db.count_songs(None).unwrap(), 2);
            assert_eq!(db.get_playlists("", 0, 10).unwrap().len(), 1);
            let map = db.server_song_map(&id).unwrap();
            let (_, local, _) = db.synced_playlists(&id).unwrap().remove("p.mix").unwrap();
            assert_eq!(
                db.playlist_songs_in_order(&local).unwrap(),
                [
                    map.remote_to_local["i.two"].clone(),
                    map.remote_to_local["i.one"].clone()
                ]
            );
        }
        let server = db.get_servers().unwrap().remove(0);
        let (stats, _) = sync_apple(&db, &server, &session, true, &|_| {}).unwrap();
        assert_eq!(stats.unwrap().updated, 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_apple_login_uses_either_an_account_or_a_token() {
        let (db, dir) = temp_library("apple_playback_account");
        let id = save_apple_account(&db, "token").unwrap();
        let key = playback_secret_id(&id);
        store_secret(&db, &key, "secret").unwrap();
        db.set_server_username(&id, Some("me")).unwrap();

        let password = |id: &str, typed: &str| playback_password(&db, id, typed.to_string());
        assert_eq!(password("me", "").unwrap(), "secret");
        assert_eq!(password("other", "typed").unwrap(), "typed");
        assert!(password("other", "").is_err());
        assert!(password("", "typed").is_err());

        clear_playback_account(&db, &id).unwrap();
        assert_eq!(db.get_servers().unwrap()[0].username, None);
        assert!(load_secret(&db, &key).is_err());
        assert_eq!(load_secret(&db, &id).unwrap(), "token");

        delete_secret(&db, &id).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn saving_the_apple_account_again_replaces_its_token() {
        let (db, dir) = temp_library("apple_account");

        let id = save_apple_account(&db, "first").unwrap();
        assert_eq!(save_apple_account(&db, "second").unwrap(), id);

        let servers = db.get_servers().unwrap();
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].kind, ServerKind::Apple);
        assert_eq!(load_secret(&db, &id).unwrap(), "second");

        let refused = connect_saved(&db, &servers[0]).err().unwrap();
        assert!(refused.to_string().contains("not an opensubsonic server"));
        let login = Login {
            name: "Renamed".into(),
            url: servers[0].url.clone(),
            username: String::new(),
            password: String::new(),
            api_key: String::new(),
            allow_plain_password: false,
        };
        assert!(update_existing_server(&db, &id, &login).is_err());

        db.remove_server(&id).unwrap();
        delete_secret(&db, &id).unwrap();
        assert!(db.get_servers().unwrap().is_empty());
        assert!(load_secret(&db, &id).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_rejected_apple_token_asks_to_sign_in_again() {
        let signed_out = anyhow::Error::from(AppleError::SignedOut("expired".into()));
        assert_eq!(failure_text(&signed_out), APPLE_SIGNED_OUT);
        assert_eq!(failure_text(&anyhow!("offline")), "offline");
    }
}
