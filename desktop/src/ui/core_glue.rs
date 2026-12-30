use crate::ui::components::context_menu::QueueChanged;
use anyhow::Context as _;
use gpui::{App, AppContext as _, AsyncApp, BorrowAppContext as _};
use std::time::Duration;
use tracing::warn;
use vleer_core::data::catalog::{self, Item};
use vleer_core::data::config::Config;
use vleer_core::data::db::Database;
use vleer_core::data::models::{Cuid, ItemKind};
use vleer_core::data::scanner::Scanner;
use vleer_core::data::streaming::APPLE_PLAYABLE;
use vleer_core::data::sync::{self, SyncManager};
use vleer_core::media::playback::{Playback, report_failure, report_unavailable};
use vleer_core::media::queue::Queue;

pub fn load_server_config(cx: &mut App) {
    let db = cx.global::<Database>().clone();
    let mut config = cx.global::<Config>().clone();
    if sync::load_server_config(&mut config, &db) {
        cx.set_global(config);
    }
}

pub fn save_server_config(cx: &mut App) {
    let db = cx.global::<Database>().clone();
    let mut config = cx.global::<Config>().clone();
    if sync::save_server_config(&mut config, &db) {
        cx.set_global(config);
    }
}

pub fn watch_library_paths(cx: &mut App) {
    cx.observe_global::<Config>(|cx| {
        let scanner = cx.global::<Scanner>().clone();
        scanner.config_changed(cx.global::<Config>(), cx.global::<Database>());
    })
    .detach();
}

const MATCH_GAP: Duration = Duration::from_secs(1);
const MATCH_IDLE: Duration = Duration::from_secs(300);

pub fn match_apple_library(cx: &mut App) {
    let db = cx.global::<Database>().clone();
    let syncing = cx.global::<SyncManager>().clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut wait = MATCH_GAP;
        loop {
            cx.background_executor().timer(wait).await;
            if syncing.any_syncing() {
                continue;
            }
            let db = db.clone();
            match cx
                .background_spawn(async move { catalog::match_step(&db) })
                .await
            {
                Ok(true) => {
                    wait = MATCH_GAP;
                    cx.update(|cx| cx.refresh_windows());
                }
                Ok(false) => wait = MATCH_IDLE,
                Err(e) => {
                    warn!("stopped checking the library against apple music: {e:#}");
                    return;
                }
            }
        }
    })
    .detach();
}

macro_rules! queue_actions {
    ($($name:ident($($arg:ident: $ty:ty),*)),+ $(,)?) => {
        $(
            pub fn $name($($arg: $ty,)* cx: &mut App) {
                cx.global::<Playback>().clone().$name($($arg),*);
                cx.set_global(QueueChanged);
            }
        )+
    };
}

queue_actions!(
    play_song_ids_now(song_ids: Vec<Cuid>),
    play_song_ids_shuffled(song_ids: Vec<Cuid>),
    play_song_now(song_id: Cuid),
    play_album_now(album_id: Cuid),
    play_artist_now(artist_id: Cuid),
    play_album_next(album_id: Cuid),
    play_album_last(album_id: Cuid),
    play_playlist_now(playlist_id: Cuid),
    play_playlist_next(playlist_id: Cuid),
    play_playlist_last(playlist_id: Cuid),
);

enum Target {
    Library(Cuid),
    Songs(Vec<Cuid>),
}

fn catalog_target(db: &Database, item: &Item) -> anyhow::Result<Target> {
    let owned = if item.is_station() {
        None
    } else {
        catalog::library_matches(db, std::slice::from_ref(item))?
            .into_iter()
            .next()
            .flatten()
    };
    if let Some(id) = owned {
        return Ok(Target::Library(id));
    }
    if !APPLE_PLAYABLE {
        return Ok(Target::Songs(Vec::new()));
    }
    let server = catalog::source(db)?.context("no Apple Music source is set up")?;
    let songs = match item.kind {
        ItemKind::Song => vec![item.clone()],
        ItemKind::Artist => {
            catalog::request(db, &server, |catalog| catalog.artist(&item.id))?.top_songs
        }
        ItemKind::Album | ItemKind::Playlist => {
            catalog::request(db, &server, |catalog| catalog.tracks(item.kind, &item.id))?
        }
    };
    Ok(Target::Songs(catalog::playable(db, &songs)?))
}

pub fn queue_catalog_item(item: Item, next: bool, cx: &mut App) {
    let db = cx.global::<Database>().clone();
    let bg = cx.background_executor().clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let kind = item.kind;
        let target = bg.spawn(async move { catalog_target(&db, &item) }).await;
        cx.update(|cx| match target {
            Ok(Target::Library(id)) => match (kind, next) {
                (ItemKind::Album, true) => play_album_next(id, cx),
                (ItemKind::Album, false) => play_album_last(id, cx),
                (ItemKind::Playlist, true) => play_playlist_next(id, cx),
                (ItemKind::Playlist, false) => play_playlist_last(id, cx),
                (ItemKind::Song | ItemKind::Artist, _) => {}
            },
            Ok(Target::Songs(ids)) if ids.is_empty() => report_unavailable(),
            Ok(Target::Songs(ids)) => {
                cx.update_global::<Queue, _>(|queue, _| {
                    if next {
                        queue.add_songs_next(ids);
                    } else {
                        queue.add_songs(ids);
                    }
                });
                cx.set_global(QueueChanged);
            }
            Err(e) => report_failure(format!("{e:#}")),
        });
    })
    .detach();
}

pub fn play_catalog_item(item: Item, cx: &mut App) {
    let db = cx.global::<Database>().clone();
    let bg = cx.background_executor().clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let kind = item.kind;
        let station = item.is_station().then(|| item.id.clone());
        let target = bg.spawn(async move { catalog_target(&db, &item) }).await;
        cx.update(|cx| match target {
            Ok(Target::Library(id)) => match kind {
                ItemKind::Song => play_song_now(id, cx),
                ItemKind::Album => play_album_now(id, cx),
                ItemKind::Artist => play_artist_now(id, cx),
                ItemKind::Playlist => play_playlist_now(id, cx),
            },
            Ok(Target::Songs(ids)) if ids.is_empty() => report_unavailable(),
            Ok(Target::Songs(mut ids)) => {
                if let Some(station) = station {
                    cx.global::<Queue>().prime_station(station, ids.clone());
                    ids.truncate(1);
                }
                play_song_ids_now(ids, cx);
            }
            Err(e) => report_failure(format!("{e:#}")),
        });
    })
    .detach();
}
