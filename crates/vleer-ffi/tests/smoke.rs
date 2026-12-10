use std::sync::Arc;

use vleer_ffi::{ConnectState, CoreEvent, CoreListener, RepeatMode, SongOrder, VleerCore};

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
}
