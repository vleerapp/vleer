use crate::ui::components::context_menu::QueueChanged;
use gpui::App;
use vleer_core::data::config::Config;
use vleer_core::data::db::Database;
use vleer_core::data::models::Cuid;
use vleer_core::data::scanner::Scanner;
use vleer_core::data::sync;
use vleer_core::media::playback::Playback;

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
