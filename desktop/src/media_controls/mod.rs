use crate::data::db::Database;
use crate::data::images::resolve_song_image;
use crate::data::models::Song;
use crate::executor::Executor;
use crate::media::controls::MediaControls;
use crate::media::playback::{Playback, PlaybackCommand};
use crate::media::queue::Queue;
use anyhow::Result;
use gpui::Global;
#[cfg(target_os = "windows")]
use gpui::Window;
#[cfg(target_os = "windows")]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::Arc;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
use linux::LinuxController as PlatformController;
#[cfg(target_os = "macos")]
use macos::MacosController as PlatformController;
#[cfg(target_os = "windows")]
use windows::WindowsController as PlatformController;

pub use crate::media::controls::PlaybackState;

#[derive(Debug, Clone, Default)]
pub(crate) struct ResolvedMetadata {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
    pub position_ms: Option<u64>,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub artwork_id: Option<String>,
    pub artwork_data: Option<Vec<u8>>,
    #[cfg(target_os = "linux")]
    pub track_id: Option<String>,
}

#[derive(Clone)]
pub struct MediaController {
    inner: Arc<MediaControllerInner>,
}

struct MediaControllerInner {
    db: Database,
    executor: Executor,
    platform: PlatformController,
}

impl Global for MediaController {}

impl MediaController {
    pub fn new(
        playback_tx: tokio::sync::mpsc::UnboundedSender<PlaybackCommand>,
        db: Database,
        executor: Executor,
    ) -> Self {
        let platform = PlatformController::new(playback_tx);
        MediaController {
            inner: Arc::new(MediaControllerInner {
                db,
                executor,
                platform,
            }),
        }
    }

    pub fn set_state(&self, state: PlaybackState) -> Result<()> {
        self.inner.platform.set_state(state)
    }

    pub async fn update_song(&self, song: Song) -> Result<()> {
        let db = self.inner.db.clone();

        let artist = Some(song.artists.join(", ")).filter(|s| !s.is_empty());

        let album = match song.album_id.clone() {
            Some(id) => db.get_album(&id).ok().flatten().map(|a| a.title),
            None => None,
        };

        let image_id = match song.image_id.clone() {
            Some(id) => Some(id),
            None => resolve_song_image(db.clone(), song.id.clone()).await.ok(),
        };

        let artwork_data = match image_id.as_deref() {
            Some(url) if url.starts_with("https://") => {
                let url = url.to_string();
                self.inner
                    .executor
                    .spawn(async move { crate::data::images::cached_artwork(&url).ok() })
                    .await
            }
            Some(id) => db.get_image(id).ok().flatten().map(|i| i.data),
            None => None,
        };

        #[cfg(any(target_os = "linux", target_os = "windows"))]
        let artwork_id = if artwork_data.is_some() {
            image_id.clone().or_else(|| Some(song.id.to_string()))
        } else {
            None
        };

        let metadata = ResolvedMetadata {
            title: Some(song.title),
            artist,
            album,
            duration_ms: Some(song.duration.max(0) as u64),
            position_ms: Some(0),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            artwork_id,
            artwork_data,
            #[cfg(target_os = "linux")]
            track_id: Some(format!("/app/vleer/track/{}", song.id)),
        };

        self.inner.platform.update_metadata(metadata)
    }

    pub fn clear_song(&self) -> Result<()> {
        self.inner.platform.clear_metadata()
    }

    pub fn set_position_ms(&self, position_ms: u64) -> Result<()> {
        self.inner.platform.set_position(position_ms)
    }

    pub fn set_can_go_next(&self, can_go_next: bool) -> Result<()> {
        self.inner.platform.set_can_go_next(can_go_next)
    }

    pub fn set_can_go_previous(&self, can_go_previous: bool) -> Result<()> {
        self.inner.platform.set_can_go_previous(can_go_previous)
    }

    #[cfg(target_os = "windows")]
    pub fn set_window_handle(&self, window: &Window) {
        if let Ok(handle) = HasWindowHandle::window_handle(window) {
            if let RawWindowHandle::Win32(handle) = handle.as_raw() {
                self.inner
                    .platform
                    .set_window_handle(handle.hwnd.get())
                    .ok();
            }
        }
    }

    pub fn start_monitor(&self, playback: Playback, queue: Queue) {
        let controller = self.clone();
        let executor = self.inner.executor.clone();
        let timer = executor.clone();
        executor
            .spawn(async move {
                let mut last_position_ms: Option<u64> = None;
                let mut last_can_next: Option<bool> = None;
                let mut last_can_prev: Option<bool> = None;

                loop {
                    timer.timer(std::time::Duration::from_millis(500)).await;

                    let position_ms = (playback.get_position().max(0.0) * 1000.0) as u64;
                    let can_next = queue.has_next();
                    let can_prev = queue.has_previous();

                    if last_position_ms != Some(position_ms) {
                        controller.set_position_ms(position_ms).ok();
                        last_position_ms = Some(position_ms);
                    }

                    if last_can_next != Some(can_next) {
                        controller.set_can_go_next(can_next).ok();
                        last_can_next = Some(can_next);
                    }

                    if last_can_prev != Some(can_prev) {
                        controller.set_can_go_previous(can_prev).ok();
                        last_can_prev = Some(can_prev);
                    }
                }
            })
            .detach();
    }
}

impl MediaControls for MediaController {
    fn set_state(&self, state: PlaybackState) {
        MediaController::set_state(self, state).ok();
    }

    fn song_changed(&self, song: Song) {
        let controller = self.clone();
        self.inner
            .executor
            .spawn(async move {
                controller.update_song(song).await.ok();
            })
            .detach();
    }

    fn clear_song(&self) {
        MediaController::clear_song(self).ok();
    }
}
