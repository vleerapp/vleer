use crate::data::models::Song;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackState {
    Playing,
    Paused,
    Stopped,
}

pub trait MediaControls: Send + Sync + 'static {
    fn set_state(&self, state: PlaybackState);
    fn song_changed(&self, song: Song);
    fn clear_song(&self);
}
