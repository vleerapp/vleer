use std::sync::Arc;

use vleer_ffi::{
    ConnectState, CoreEvent, CoreListener, ItemKind, QualityKind, RepeatMode, SongOrder, VleerCore,
};

struct Quiet;

impl CoreListener for Quiet {
    fn on_event(&self, _: CoreEvent) {}
}

fn temp(name: &str) -> String {
    let dir = std::env::temp_dir().join(format!("vleer-ffi-{name}-{}", std::process::id()));
    dir.to_string_lossy().into_owned()
}

#[test]
fn starts_with_an_empty_library_and_queue() {
    let core = VleerCore::new(temp("data"), temp("config"), temp("cache"), Arc::new(Quiet))
        .expect("core should start");

    assert_eq!(core.song_count(None).unwrap(), 0);
    assert!(
        core.songs(None, SongOrder::Default, true, 0, 50)
            .unwrap()
            .is_empty()
    );
    assert!(core.albums(String::new(), 0, 50).unwrap().is_empty());
    assert!(core.servers().unwrap().is_empty());
    assert!(core.library_recent(50).unwrap().is_empty());
    assert!(matches!(core.connect_state(), ConnectState::Idle));

    assert!(core.queue_current().is_none());
    assert!(!core.queue_has_next());

    let queue = core.queue_state().unwrap();
    assert!(queue.items.is_empty());
    assert!(!queue.shuffle);
    assert_eq!(queue.repeat, RepeatMode::Off);

    let playlist = core.create_playlist("  Mix ".to_string()).unwrap();
    assert_eq!(playlist.name, "Mix");
    core.rename_playlist(playlist.id.clone(), "Other".to_string())
        .unwrap();
    assert_eq!(
        core.playlist_info(playlist.id.clone())
            .unwrap()
            .unwrap()
            .name,
        "Other"
    );
    assert!(
        core.download_menu(ItemKind::Playlist, playlist.id)
            .download
            .is_none()
    );

    let mut appearance = core.appearance();
    appearance.fft_size = 2048;
    appearance.peak_caps = true;
    core.set_appearance(appearance);
    assert_eq!(core.appearance().fft_size, 2048);
    assert!(core.appearance().peak_caps);

    let mut quality = core.quality(QualityKind::Stream);
    assert_eq!(quality.format, "original");
    quality.format = "mp3".to_string();
    core.set_quality(QualityKind::Stream, quality);
    assert_eq!(core.quality(QualityKind::Stream).format, "mp3");

    assert_eq!(core.download_usage().count, 0);
    assert!(core.lyrics("missing".to_string()).is_none());
}
