use std::sync::Arc;

use parking_lot::Mutex;
use vleer_core::data::models::Cuid;
use vleer_core::services::lastfm::PlaybackProbe;

use crate::core::VleerCore;

#[derive(Default)]
pub(crate) struct Report {
    song_id: Option<Cuid>,
    position: f32,
    paused: bool,
}

pub(crate) type SharedReport = Arc<Mutex<Report>>;

pub(crate) struct Probe(pub SharedReport);

impl PlaybackProbe for Probe {
    fn current_song_id(&self) -> Option<Cuid> {
        self.0.lock().song_id.clone()
    }

    fn position(&self) -> f32 {
        self.0.lock().position
    }

    fn is_paused(&self) -> bool {
        self.0.lock().paused
    }
}

#[uniffi::export]
impl VleerCore {
    pub fn report_playback(&self, song_id: Option<String>, position: f64, paused: bool) {
        *self.report.lock() = Report {
            song_id: song_id.map(Cuid::from),
            position: position as f32,
            paused,
        };
    }
}
