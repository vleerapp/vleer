use super::equalizer::{Equalizer, EqualizerSource};
use super::gain::{GainControl, GainSource, Handoff, HandoffState, Normalization};
use super::queue::Queue;
use super::read_ahead::{Buffering, ReadAhead, Silence};
use crate::data::config::{Config, EqualizerSettings, QualitySetting};
use crate::data::db::Database;
use crate::data::loudness::normalization_gain;
use crate::data::models::{Cuid, EventType, Song};
use crate::data::streaming::{AudioInfo, Signal, audio_info};
use crate::data::sync::SyncManager;
use crate::events::{BackgroundUiEvent, BackgroundUiNotifier};
use crate::executor::Executor;
use crate::media::controls::{MediaControls, PlaybackState};
use crate::media::visualizer::{VisualizerSource, VisualizerState};
use anyhow::{Context, Result};
use parking_lot::Mutex;
use rodio::mixer::Mixer;
use rodio::source::Source;
use rodio::{DeviceSinkBuilder, MixerDeviceSink, Player as Sink};
use std::num::NonZero;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::status::StatusColor;

use tokio::sync::mpsc;
use tracing::{debug, error};

const REMOTE_PLAYBACK_STATUS: &str = "playback.error";
const STREAM_FAILED: &str = "Could not stream this song";

pub fn report_failure(reason: impl std::fmt::Display) {
    crate::status::status().set(
        REMOTE_PLAYBACK_STATUS,
        format!("Could not play this song: {reason}"),
        None,
        StatusColor::Warning,
    );
}

pub fn clear_failure() {
    crate::status::status().clear(REMOTE_PLAYBACK_STATUS);
}

pub fn report_unavailable() {
    report_failure(crate::data::streaming::APPLE_UNAVAILABLE);
}

enum PlaybackInput {
    File(String),
    Remote(crate::data::streaming::RemoteReader, String),
}

const PRELOAD_AFTER: f32 = 5.0;
const QUEUE_WINDOW: f32 = 5.0;
const EARLY_END_MARGIN: f32 = 5.0;
const SILENCE_POLL: Duration = Duration::from_millis(5);
const SILENCE_TIMEOUT: Duration = Duration::from_millis(250);
const SCRUB_INTERVAL: Duration = Duration::from_millis(40);
const SCRUB_SNIPPET: Duration = Duration::from_millis(120);

#[derive(Debug, Clone)]
pub enum PlaybackCommand {
    #[allow(dead_code)]
    PlayPause,
    Play,
    Pause,
    Stop,
    Next,
    Previous,
    Seek(f32),
}

struct ExistingMixer {
    mixer: Mixer,
}

struct PreparedPlayback {
    _device: Option<MixerDeviceSink>,
    mixer: Mixer,
    sink: Arc<Sink>,
    gain: Arc<GainControl>,
    norm: Arc<Normalization>,
    current_file: String,
    lufs: Option<f32>,
    device_lost: Option<Arc<AtomicBool>>,
    silence: Option<Silence>,
    signal: Signal,
    audio: AudioInfo,
    broken: Arc<AtomicBool>,
}

struct Decoded {
    source: ReadAhead,
    path: String,
    signal: Signal,
    broken: Arc<AtomicBool>,
}

struct Ready {
    song: Song,
    decoded: Decoded,
    audio: AudioInfo,
}

struct Queued {
    song: Song,
    current_file: String,
    lufs: Option<f32>,
    audio: AudioInfo,
    silence: Silence,
    norm: Arc<Normalization>,
    handoff: Arc<HandoffState>,
    played: f32,
    broken: Arc<AtomicBool>,
}

enum Upcoming {
    Preparing(Cuid),
    Failed(Cuid),
    Ready(Box<Ready>),
    Queued(Box<Queued>),
}

impl Upcoming {
    fn id(&self) -> &Cuid {
        match self {
            Self::Preparing(id) | Self::Failed(id) => id,
            Self::Ready(ready) => &ready.song.id,
            Self::Queued(queued) => &queued.song.id,
        }
    }
}

type PendingSeek = Arc<Mutex<Option<(u64, f32)>>>;

struct SeekJob {
    sink: Arc<Sink>,
    gain: Option<Arc<GainControl>>,
    position: f32,
    resume: bool,
    generation: u64,
    pending: PendingSeek,
}

impl SeekJob {
    fn run(self) {
        if let Err(e) = self.sink.try_seek(Duration::from_secs_f32(self.position)) {
            debug!("Seek failed: {}", e);
        }
        {
            let mut pending = self.pending.lock();
            if pending.is_some_and(|(generation, _)| generation == self.generation) {
                *pending = None;
            }
        }
        if self.resume {
            self.sink.play();
            if let Some(gain) = &self.gain {
                gain.set_muted(false);
            }
        }
    }
}

fn seek_sender() -> &'static std::sync::mpsc::Sender<SeekJob> {
    static SEEK_TX: OnceLock<std::sync::mpsc::Sender<SeekJob>> = OnceLock::new();
    SEEK_TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<SeekJob>();
        std::thread::Builder::new()
            .name("seek".into())
            .spawn(move || {
                while let Ok(mut job) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        job = newer;
                    }
                    job.run();
                }
            })
            .expect("could not start the seek thread");
        tx
    })
}

struct State {
    _device: Option<MixerDeviceSink>,
    mixer: Option<Mixer>,
    sink: Option<Arc<Sink>>,
    silence: Option<Silence>,
    pending_seek: PendingSeek,
    seek_generation: u64,
    gain: Option<Arc<GainControl>>,
    norm: Option<Arc<Normalization>>,
    upcoming: Option<Upcoming>,
    equalizer: Arc<Mutex<Equalizer>>,
    volume: f32,
    paused: bool,
    current_file: Option<String>,
    current_lufs: Option<f32>,
    audio: Option<AudioInfo>,
    pause_token: u64,
    last_scrub: Option<Instant>,
    scrubbing: bool,
    scrub_resume: bool,
    visualizer_state: VisualizerState,
    command_rx: Option<mpsc::UnboundedReceiver<PlaybackCommand>>,
    load_token: u64,
    loading: bool,
    device_lost: Arc<AtomicBool>,
    recover_attempt: Option<Instant>,
    recovering: bool,
    resume: Option<(f32, bool)>,
    broken: Arc<AtomicBool>,
    interrupted: Option<f32>,
    start_at: Option<f32>,
}

struct Shared {
    state: Mutex<State>,
    db: Database,
    config: Config,
    queue: Queue,
    executor: Executor,
    notifier: Option<BackgroundUiNotifier>,
    sync: OnceLock<SyncManager>,
    controls: OnceLock<Arc<dyn MediaControls>>,
}

impl Shared {
    fn notify(&self, event: BackgroundUiEvent) {
        if let Some(notifier) = &self.notifier {
            notifier.notify(event);
        }
    }

    fn report_state(&self, state: PlaybackState) {
        if let Some(controls) = self.controls.get() {
            controls.set_state(state);
        }
    }
}

#[derive(Clone)]
pub struct Playback {
    shared: Arc<Shared>,
}

gpui_global!(Playback);

struct EventRecord {
    event_type: EventType,
    song_id: Cuid,
    playlist_id: Option<Cuid>,
    position: i64,
    unix_seconds: f64,
    background_ui: Option<BackgroundUiNotifier>,
}

static EVENT_TX: OnceLock<std::sync::mpsc::Sender<EventRecord>> = OnceLock::new();

static PLAYBACK_CMD_TX: OnceLock<mpsc::UnboundedSender<PlaybackCommand>> = OnceLock::new();

impl Playback {
    pub fn new(
        db: Database,
        config: Config,
        queue: Queue,
        executor: Executor,
        notifier: Option<BackgroundUiNotifier>,
    ) -> Result<Self> {
        let (tx, rx) = mpsc::unbounded_channel();
        PLAYBACK_CMD_TX.set(tx).ok();

        let mut state = State::new()?;
        state.command_rx = Some(rx);
        state.apply_config(&config);

        let playback = Self {
            shared: Arc::new(Shared {
                state: Mutex::new(state),
                db,
                config,
                queue,
                executor,
                notifier,
                sync: OnceLock::new(),
                controls: OnceLock::new(),
            }),
        };
        playback.start_command_processor();
        Ok(playback)
    }

    pub fn command_sender() -> mpsc::UnboundedSender<PlaybackCommand> {
        PLAYBACK_CMD_TX
            .get()
            .expect("Playback not initialized")
            .clone()
    }

    pub fn set_sync_manager(&self, sync: SyncManager) {
        self.shared.sync.set(sync).ok();
    }

    pub fn set_media_controls(&self, controls: Arc<dyn MediaControls>) {
        self.shared.controls.set(controls).ok();
    }

    fn start_command_processor(&self) {
        let mut rx = self
            .shared
            .state
            .lock()
            .command_rx
            .take()
            .expect("command_rx already taken; start_command_processor called twice");

        let playback = self.clone();
        self.shared
            .executor
            .spawn(async move {
                while let Some(cmd) = rx.recv().await {
                    match cmd {
                        PlaybackCommand::PlayPause => playback.play_pause(),
                        PlaybackCommand::Play => playback.play(),
                        PlaybackCommand::Pause => playback.pause(),
                        PlaybackCommand::Stop => playback.stop(),
                        PlaybackCommand::Next => playback.next(),
                        PlaybackCommand::Previous => playback.previous(),
                        PlaybackCommand::Seek(position) => {
                            playback.seek(position).ok();
                        }
                    }
                }
            })
            .detach();
    }

    pub fn start_monitor(&self) {
        let playback = self.clone();
        self.shared
            .executor
            .spawn(async move {
                loop {
                    playback
                        .shared
                        .executor
                        .timer(Duration::from_millis(100))
                        .await;

                    let lost = {
                        let state = playback.shared.state.lock();
                        state.device_lost() && !state.get_loading()
                    };
                    if lost {
                        playback.recover_device();
                    }

                    let should_advance = {
                        let mut state = playback.shared.state.lock();
                        state.follow_upcoming(&playback.shared);
                        state.output_ready()
                            && state.empty()
                            && state.get_playing()
                            && !state.get_loading()
                            && !state.is_scrubbing()
                    };
                    if should_advance {
                        playback.advance_auto();
                    }
                }
            })
            .detach();
    }

    fn with<T>(&self, f: impl FnOnce(&mut State, &Arc<Shared>) -> T) -> T {
        let mut state = self.shared.state.lock();
        f(&mut state, &self.shared)
    }

    pub fn replace_current_song(&self, remapped: &[(Cuid, Cuid)]) {
        self.with(|s, _| s.replace_current_song(remapped));
    }

    pub fn refresh_normalization(&self) {
        self.with(|s, sh| s.refresh_normalization(sh));
    }

    pub fn adopt_download(&self) {
        self.with(|s, sh| s.adopt_download(sh));
    }

    pub fn recover_device(&self) {
        self.with(|s, sh| s.recover_device(sh));
    }

    pub fn play(&self) {
        self.with(|s, sh| s.play(sh));
    }

    pub fn pause(&self) {
        self.with(|s, sh| s.pause(sh));
    }

    pub fn stop(&self) {
        self.with(|s, sh| s.stop(sh));
    }

    pub fn play_pause(&self) {
        self.with(|s, sh| s.play_pause(sh));
    }

    pub fn seek(&self, position: f32) -> Result<()> {
        self.with(|s, sh| s.seek(position, sh))
    }

    pub fn scrub(&self, position: f32) {
        self.with(|s, sh| s.scrub(position, sh));
    }

    pub fn finish_scrub(&self, position: f32) -> Result<()> {
        self.with(|s, sh| s.finish_scrub(position, sh))
    }

    pub fn set_volume(&self, volume: f32) {
        self.with(|s, _| s.set_volume(volume));
    }

    pub fn play_queue(&self) {
        self.with(|s, sh| s.play_queue(sh));
    }

    pub fn next(&self) {
        self.with(|s, sh| s.next(sh));
    }

    pub fn advance_auto(&self) {
        self.with(|s, sh| s.advance_auto(sh));
    }

    pub fn previous(&self) {
        self.with(|s, sh| s.previous(sh));
    }

    pub fn device_lost(&self) -> bool {
        self.shared.state.lock().device_lost()
    }

    pub fn get_volume(&self) -> f32 {
        self.shared.state.lock().volume
    }

    pub fn get_paused(&self) -> bool {
        self.shared.state.lock().paused
    }

    pub fn get_playing(&self) -> bool {
        !self.shared.state.lock().paused
    }

    pub fn is_scrubbing(&self) -> bool {
        self.shared.state.lock().scrubbing
    }

    pub fn get_loading(&self) -> bool {
        self.shared.state.lock().loading
    }

    pub fn get_position(&self) -> f32 {
        self.shared.state.lock().get_position()
    }

    pub fn get_audio_info(&self) -> Option<AudioInfo> {
        self.shared.state.lock().audio.clone()
    }

    pub fn output_ready(&self) -> bool {
        self.shared.state.lock().output_ready()
    }

    pub fn empty(&self) -> bool {
        self.shared.state.lock().empty()
    }

    pub fn visualizer_state(&self) -> VisualizerState {
        self.shared.state.lock().visualizer_state.clone()
    }

    pub fn get_spectrum(&self) -> [f32; 4] {
        *self.shared.state.lock().visualizer_state.bands.lock()
    }

    pub fn apply_eq_settings(&self, gains: &[f32], q_values: &[f32]) {
        self.shared.state.lock().apply_eq_settings(gains, q_values);
    }

    pub fn set_eq_enabled(&self, enabled: bool) {
        self.shared.state.lock().set_eq_enabled(enabled);
    }

    pub fn apply_config(&self, config: &Config) {
        self.shared.state.lock().apply_config(config);
    }

    pub fn set_visualizer_enabled(&self, enabled: bool) {
        self.shared
            .state
            .lock()
            .visualizer_state
            .set_enabled(enabled);
    }

    pub fn set_spectrum_enabled(&self, enabled: bool) {
        self.shared
            .state
            .lock()
            .visualizer_state
            .set_tap_enabled(enabled);
    }

    pub fn play_song_ids_now(&self, song_ids: Vec<Cuid>) {
        if song_ids.is_empty() {
            return;
        }
        let queue = &self.shared.queue;
        queue.clear();
        queue.set_current_playlist_id(None);
        queue.add_songs(song_ids);
        self.play_queue();
        self.shared.notify(BackgroundUiEvent::QueueChanged);
    }

    pub fn play_song_ids_shuffled(&self, song_ids: Vec<Cuid>) {
        if song_ids.is_empty() {
            return;
        }
        let queue = &self.shared.queue;
        queue.clear();
        queue.add_songs(song_ids);
        queue.set_shuffle(true);
        self.play_queue();
        self.shared.notify(BackgroundUiEvent::QueueChanged);
    }

    pub fn play_song_now(&self, song_id: Cuid) {
        self.play_song_ids_now(vec![song_id]);
    }

    fn with_song_ids(
        &self,
        lookup: impl FnOnce(&Database) -> Vec<Cuid> + Send + 'static,
        then: impl FnOnce(&Playback, Vec<Cuid>) + Send + 'static,
    ) {
        let playback = self.clone();
        let db = self.shared.db.clone();
        self.shared
            .executor
            .spawn(async move {
                let song_ids = lookup(&db);
                if !song_ids.is_empty() {
                    then(&playback, song_ids);
                }
            })
            .detach();
    }

    pub fn play_album_now(&self, album_id: Cuid) {
        self.with_song_ids(
            move |db| album_song_ids(db, &album_id),
            |playback, song_ids| playback.play_song_ids_now(song_ids),
        );
    }

    pub fn play_artist_now(&self, artist_id: Cuid) {
        self.with_song_ids(
            move |db| db.get_artist_song_ids(&artist_id).unwrap_or_default(),
            |playback, song_ids| playback.play_song_ids_now(song_ids),
        );
    }

    pub fn play_album_next(&self, album_id: Cuid) {
        self.with_song_ids(
            move |db| album_song_ids(db, &album_id),
            |playback, song_ids| playback.queue_next(song_ids),
        );
    }

    pub fn play_album_last(&self, album_id: Cuid) {
        self.with_song_ids(
            move |db| album_song_ids(db, &album_id),
            |playback, song_ids| playback.queue_last(song_ids),
        );
    }

    pub fn play_playlist_now(&self, playlist_id: Cuid) {
        let playing = playlist_id.clone();
        self.with_song_ids(
            move |db| playlist_song_ids(db, &playlist_id),
            move |playback, song_ids| {
                playback.play_song_ids_now(song_ids);
                playback.shared.queue.set_current_playlist_id(Some(playing));
            },
        );
    }

    pub fn play_playlist_next(&self, playlist_id: Cuid) {
        self.with_song_ids(
            move |db| playlist_song_ids(db, &playlist_id),
            |playback, song_ids| playback.queue_next(song_ids),
        );
    }

    pub fn play_playlist_last(&self, playlist_id: Cuid) {
        self.with_song_ids(
            move |db| playlist_song_ids(db, &playlist_id),
            |playback, song_ids| playback.queue_last(song_ids),
        );
    }

    fn queue_next(&self, song_ids: Vec<Cuid>) {
        self.shared.queue.add_songs_next(song_ids);
        self.shared.notify(BackgroundUiEvent::QueueChanged);
    }

    fn queue_last(&self, song_ids: Vec<Cuid>) {
        self.shared.queue.add_songs(song_ids);
        self.shared.notify(BackgroundUiEvent::QueueChanged);
    }
}

fn album_song_ids(db: &Database, album_id: &Cuid) -> Vec<Cuid> {
    db.get_album_songs(album_id)
        .unwrap_or_default()
        .into_iter()
        .map(|song| song.id)
        .collect()
}

fn playlist_song_ids(db: &Database, playlist_id: &Cuid) -> Vec<Cuid> {
    db.get_playlist_songs(playlist_id)
        .unwrap_or_default()
        .into_iter()
        .map(|entry| entry.song.id)
        .collect()
}

impl State {
    fn open_input(
        db: &Database,
        song: &Song,
        quality: &QualitySetting,
        notifier: Option<BackgroundUiNotifier>,
        ahead: bool,
    ) -> Result<Option<(PlaybackInput, AudioInfo)>> {
        let local = song
            .file_path
            .clone()
            .filter(|path| std::path::Path::new(path).exists());
        let downloaded = db
            .downloaded_file(&song.id)
            .ok()
            .flatten()
            .map(|name| crate::data::downloads::downloads_dir().join(name))
            .filter(|path| path.exists());
        if ahead
            && local.is_none()
            && downloaded.is_none()
            && crate::data::streaming::needs_apple(db, &song.id)
        {
            return Ok(None);
        }
        let mut audio = audio_info(
            db,
            &song.id,
            quality,
            local.as_deref().map(std::path::Path::new),
            downloaded.as_deref(),
        );
        let input = match (local, downloaded) {
            (Some(path), _) => PlaybackInput::File(path),
            (None, Some(path)) => PlaybackInput::File(path.to_string_lossy().into_owned()),
            (None, None) => {
                let reader = crate::data::streaming::open_remote(db, &song.id, quality)
                    .context(STREAM_FAILED)?;
                if song.lufs.is_none() {
                    crate::data::loudness::measure_when_streamed(
                        &reader,
                        db.clone(),
                        song.id.clone(),
                        notifier,
                    );
                }
                if let Some(measured) = reader.measured_info(song.duration) {
                    audio = measured;
                }
                PlaybackInput::Remote(reader, format!("remote:{}", song.id))
            }
        };
        Ok(Some((input, audio)))
    }

    fn decode(input: PlaybackInput) -> Result<Decoded> {
        let mut broken = Arc::default();
        let (decoder, bit_depth, path, buffering) = match input {
            PlaybackInput::File(path) => (
                crate::data::metadata::open_decoder(&path)
                    .with_context(|| format!("Failed to decode audio file: {:?}", path))?,
                crate::data::metadata::file_bit_depth(&path),
                path,
                Buffering::LOCAL,
            ),
            PlaybackInput::Remote(reader, label) => {
                let header = reader.fork();
                broken = reader.broken();
                (
                    crate::data::metadata::open_remote_decoder(reader)
                        .context("Failed to decode the streamed audio")?,
                    crate::data::metadata::remote_bit_depth(header),
                    label,
                    Buffering::REMOTE,
                )
            }
        };
        let source = ReadAhead::new(decoder, buffering).context("could not buffer the audio")?;
        let signal = Signal {
            sample_rate: source.sample_rate().get(),
            bit_depth,
        };
        Ok(Decoded {
            source,
            path,
            signal,
            broken,
        })
    }

    fn prepare_playback(
        input: PlaybackInput,
        lufs: Option<f32>,
        volume: f32,
        eq_settings: EqualizerSettings,
        equalizer: Arc<Mutex<Equalizer>>,
        visualizer_state: VisualizerState,
        existing_mixer: Option<ExistingMixer>,
    ) -> Result<PreparedPlayback> {
        Self::connect(
            Self::decode(input)?,
            lufs,
            volume,
            eq_settings,
            equalizer,
            visualizer_state,
            existing_mixer,
        )
    }

    fn connect(
        decoded: Decoded,
        lufs: Option<f32>,
        volume: f32,
        eq_settings: EqualizerSettings,
        equalizer: Arc<Mutex<Equalizer>>,
        visualizer_state: VisualizerState,
        existing_mixer: Option<ExistingMixer>,
    ) -> Result<PreparedPlayback> {
        let Decoded {
            source,
            path,
            signal,
            broken,
        } = decoded;
        let silence = Some(source.silence());
        let sample_rate = source.sample_rate();
        let channels = source.channels();

        debug!("Audio file: {:?}Hz, {:?} channels", sample_rate, channels);

        let (new_device, mixer, lost) = if let Some(existing) = existing_mixer {
            (None, existing.mixer, None)
        } else {
            let lost = Arc::new(AtomicBool::new(false));
            let device = open_output(lost.clone()).context("Failed to open audio device")?;
            let m = device.mixer().clone();
            (Some(device), m, Some(lost))
        };

        let sink = Sink::connect_new(&mixer);

        let sample_rate_u32: u32 = sample_rate.get();
        *equalizer.lock() = Equalizer::from_settings(sample_rate_u32, &eq_settings);

        let eq_source = EqualizerSource::new(source, equalizer.clone());
        let visualized = VisualizerSource::new(eq_source, visualizer_state);
        let gain_control = GainControl::new(Self::compute_log_volume(volume), true);
        let norm = Normalization::new(normalization_gain(lufs));
        let smoothed = GainSource::new(visualized, gain_control.clone(), norm.clone());

        sink.append(smoothed);
        sink.pause();

        Ok(PreparedPlayback {
            _device: new_device,
            mixer,
            sink: Arc::new(sink),
            gain: gain_control,
            norm,
            current_file: path,
            lufs,
            device_lost: lost,
            silence,
            signal,
            audio: AudioInfo::default(),
            broken,
        })
    }

    fn replace_current_song(&mut self, remapped: &[(Cuid, Cuid)]) {
        let Some(id) = self
            .current_file
            .as_deref()
            .and_then(|file| file.strip_prefix("remote:"))
        else {
            return;
        };
        if let Some((_, new)) = remapped.iter().find(|(old, _)| old.as_str() == id) {
            self.current_file = Some(format!("remote:{new}"));
        }
    }

    fn refresh_normalization(&mut self, sh: &Arc<Shared>) {
        if self.current_lufs.is_some() {
            return;
        }
        let (Some(norm), Some(id)) = (self.norm.clone(), sh.queue.get_current_song_id()) else {
            return;
        };
        let lufs = sh
            .db
            .get_song(&id)
            .ok()
            .flatten()
            .and_then(|song| song.lufs);
        if let Some(lufs) = lufs {
            self.current_lufs = Some(lufs);
            norm.set(normalization_gain(Some(lufs)));
        }
    }

    fn load_song_by_id(&mut self, sh: &Arc<Shared>, song_id: Cuid) {
        self.load_song(sh, song_id, true);
    }

    fn load_song(&mut self, sh: &Arc<Shared>, song_id: Cuid, may_resync: bool) {
        let db = sh.db.clone();
        let settings = sh.config.get();
        let eq_settings = settings.playback.equalizer.clone();
        let equalizer = self.equalizer.clone();
        let visualizer_state = self.visualizer_state.clone();
        let volume = self.volume;
        let stream_quality = settings.servers.stream.clone();
        let executor = sh.executor.clone();
        let notifier = sh.notifier.clone();

        self.load_token = self.load_token.wrapping_add(1);
        let token = self.load_token;
        self.loading = true;
        self.audio = None;
        let start_at = self.start_at.take();
        self.interrupted = None;
        let ready = match self.upcoming.take() {
            Some(Upcoming::Ready(ready)) if ready.song.id == song_id => Some(ready),
            _ => None,
        };
        self.retire_sink(sh);
        let existing_mixer = if self.device_lost() {
            None
        } else {
            self.existing_mixer()
        };

        let sh = sh.clone();
        executor
            .clone()
            .spawn(async move {
                let stream_db = db.clone();
                let stream_quality = stream_quality.clone();
                let retry_song = song_id.clone();
                let song = executor.spawn(async move { db.get_song(&song_id) }).await;

                let Some(song) = song.ok().flatten() else {
                    let mut playback = sh.state.lock();
                    if playback.load_token == token {
                        playback.loading = false;
                        if !may_resync {
                            crate::status::status().set(
                                REMOTE_PLAYBACK_STATUS,
                                "This song is no longer on the server".to_string(),
                                None,
                                StatusColor::Warning,
                            );
                        }
                    }
                    return;
                };

                let lufs = song.lufs;
                let opening = song.clone();
                let dialogs = crate::prompt::dialogs_shown();

                let prepared = executor
                    .spawn(async move {
                        let (decoded, mut audio) = match ready {
                            Some(ready) => (ready.decoded, ready.audio),
                            None => {
                                let (input, audio) = State::open_input(
                                    &stream_db,
                                    &opening,
                                    &stream_quality,
                                    notifier,
                                    false,
                                )?
                                .context(STREAM_FAILED)?;
                                (State::decode(input)?, audio)
                            }
                        };
                        let mut prepared = State::connect(
                            decoded,
                            lufs,
                            volume,
                            eq_settings,
                            equalizer,
                            visualizer_state,
                            existing_mixer,
                        )?;
                        audio.signal = Some(prepared.signal);
                        prepared.audio = audio;
                        anyhow::Ok(prepared)
                    })
                    .await;

                let prepared = match prepared {
                    Ok(prepared) => prepared,
                    Err(e) => {
                        error!("Failed to open track: {:#}", e);
                        let apple = e
                            .downcast_ref::<crate::data::streaming::AppleFailed>()
                            .map(ToString::to_string);
                        if may_resync && apple.is_none() && e.to_string() == STREAM_FAILED {
                            let sync = (|| {
                                if sh.state.lock().load_token != token {
                                    return None;
                                }
                                let sync = sh.sync.get()?.clone();
                                crate::status::status().set(
                                    REMOTE_PLAYBACK_STATUS,
                                    "Syncing with the server".to_string(),
                                    None,
                                    StatusColor::Accent,
                                );
                                Some(sync.sync_task(sh.db.clone(), false))
                            })();
                            if let Some(sync) = sync {
                                sync.await;
                                let mut playback = sh.state.lock();
                                if playback.load_token == token {
                                    playback.start_at = start_at;
                                    playback.load_song(&sh, retry_song, false);
                                }
                                return;
                            }
                        }
                        let mut playback = sh.state.lock();
                        if playback.load_token == token {
                            playback.loading = false;
                            playback.hold(&sh, start_at.unwrap_or(0.0));
                            match apple {
                                Some(_) if crate::prompt::dialogs_shown() != dialogs => {
                                    clear_failure()
                                }
                                Some(reason) => report_failure(reason),
                                None => report_failure(e),
                            }
                        }
                        return;
                    }
                };

                debug!("Track prepared, applying to playback state");
                crate::status::status().clear(REMOTE_PLAYBACK_STATUS);

                let applied = {
                    let mut playback = sh.state.lock();
                    debug!("load_token: {}, token: {}", playback.load_token, token);
                    if playback.load_token != token {
                        debug!("Token mismatch, skipping");
                        false
                    } else {
                        if let Some(device) = prepared._device {
                            if let Some(old) = playback._device.replace(device) {
                                sh.executor.spawn(async move { drop(old) }).detach();
                            }
                            playback.mixer = Some(prepared.mixer);
                            if let Some(lost) = prepared.device_lost {
                                playback.device_lost = lost;
                            }
                        }
                        playback.sink = Some(prepared.sink);
                        playback.silence = prepared.silence;
                        *playback.pending_seek.lock() = None;
                        playback.gain = Some(prepared.gain);
                        playback.norm = Some(prepared.norm);
                        playback.current_file = Some(prepared.current_file);
                        playback.current_lufs = prepared.lufs;
                        playback.audio = Some(prepared.audio);
                        playback.broken = prepared.broken;
                        playback.paused = true;
                        playback.loading = false;
                        let event = match start_at.filter(|position| *position > 0.0) {
                            Some(position) => {
                                playback.resume_at(position, true, &sh);
                                EventType::Resume
                            }
                            None => {
                                playback.play(&sh);
                                EventType::Play
                            }
                        };
                        debug!("Song applied to playback");
                        playback.log_event(&sh, event, Some(song.id.clone()));
                        playback.adopt_download(&sh);
                        true
                    }
                };

                if !applied {
                    debug!("Song not applied (token mismatch)");
                    return;
                }

                sh.queue
                    .set_current_song_cache(song.id.clone(), song.clone());
                debug!("Song cached in queue");

                if let Some(controls) = sh.controls.get() {
                    controls.song_changed(song);
                }
            })
            .detach();
    }

    fn new() -> Result<Self> {
        let equalizer = Arc::new(Mutex::new(Equalizer::new(44100, 2)));
        let device_lost = Arc::new(AtomicBool::new(false));
        let (device, mixer) = match open_output(device_lost.clone()) {
            Ok(device) => {
                let mixer = device.mixer().clone();
                (Some(device), Some(mixer))
            }
            Err(e) => {
                debug!("the audio device is not open yet: {e}");
                (None, None)
            }
        };

        Ok(Self {
            _device: device,
            mixer,
            sink: None,
            silence: None,
            pending_seek: Arc::default(),
            seek_generation: 0,
            gain: None,
            norm: None,
            upcoming: None,
            equalizer,
            volume: 0.5,
            paused: true,
            current_file: None,
            current_lufs: None,
            audio: None,
            pause_token: 0,
            last_scrub: None,
            scrubbing: false,
            scrub_resume: false,
            visualizer_state: VisualizerState::default(),
            command_rx: None,
            load_token: 0,
            loading: false,
            device_lost,
            recover_attempt: None,
            recovering: false,
            resume: None,
            broken: Arc::default(),
            interrupted: None,
            start_at: None,
        })
    }

    fn device_lost(&self) -> bool {
        self.device_lost.load(Ordering::SeqCst)
    }

    fn recover_device(&mut self, sh: &Arc<Shared>) {
        if self.recovering
            || self
                .recover_attempt
                .is_some_and(|last| last.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        self.recover_attempt = Some(Instant::now());

        if self.resume.is_none() {
            self.resume = Some((self.get_position(), !self.paused));
        }
        self.gain = None;
        self.norm = None;
        self.upcoming = None;
        self.silence = None;
        let old = (self._device.take(), self.mixer.take(), self.sink.take());
        let executor = sh.executor.clone();

        let Some(path) = self.current_file.clone() else {
            self.device_lost.store(false, Ordering::SeqCst);
            self.resume = None;
            executor.spawn(async move { drop(old) }).detach();
            return;
        };

        self.recovering = true;
        let token = self.load_token;
        let lufs = self.current_lufs;
        let volume = self.volume;
        let settings = sh.config.get();
        let eq_settings = settings.playback.equalizer.clone();
        let stream_quality = settings.servers.stream.clone();
        let equalizer = self.equalizer.clone();
        let visualizer_state = self.visualizer_state.clone();
        let db = sh.db.clone();

        let sh = sh.clone();
        executor
            .clone()
            .spawn(async move {
                let prepared = executor
                    .spawn(async move {
                        drop(old);
                        let input = match path.strip_prefix("remote:") {
                            Some(id) => PlaybackInput::Remote(
                                crate::data::streaming::open_remote(
                                    &db,
                                    &Cuid::from(id.to_string()),
                                    &stream_quality,
                                )?,
                                path.clone(),
                            ),
                            None => PlaybackInput::File(path),
                        };
                        State::prepare_playback(
                            input,
                            lufs,
                            volume,
                            eq_settings,
                            equalizer,
                            visualizer_state,
                            None,
                        )
                    })
                    .await;

                let mut playback = sh.state.lock();
                playback.recovering = false;
                if playback.load_token != token {
                    playback.resume = None;
                    return;
                }
                match prepared {
                    Ok(prepared) => {
                        playback._device = prepared._device;
                        playback.mixer = Some(prepared.mixer);
                        playback.sink = Some(prepared.sink);
                        playback.silence = prepared.silence;
                        playback.gain = Some(prepared.gain);
                        playback.norm = Some(prepared.norm);
                        if let Some(lost) = prepared.device_lost {
                            playback.device_lost = lost;
                        }
                        playback.broken = prepared.broken;
                        playback.recover_attempt = None;
                        let (position, was_playing) =
                            playback.resume.take().unwrap_or((0.0, false));
                        playback.resume_at(position, was_playing, &sh);
                        playback.recovering = false;
                        playback.adopt_download(&sh);
                        debug!("Recovered audio device at {:.1}s", position);
                    }
                    Err(e) => error!("Failed to recover audio device: {:#}", e),
                }
            })
            .detach();
    }

    fn resume_at(&mut self, position: f32, was_playing: bool, sh: &Arc<Shared>) {
        self.paused = true;
        let resumes_after_seek =
            self.seek_raw(position, was_playing).unwrap_or(false) && was_playing;
        if resumes_after_seek {
            self.paused = false;
            self.pause_token = self.pause_token.wrapping_add(1);
            sh.report_state(PlaybackState::Playing);
        } else if was_playing {
            self.play(sh);
        }
    }

    fn adopt_download(&mut self, sh: &Arc<Shared>) {
        if self.loading || self.recovering || self.device_lost() || self.sink.is_none() {
            return;
        }
        let Some(streamed) = self.current_file.clone() else {
            return;
        };
        let Some(id) = streamed.strip_prefix("remote:") else {
            return;
        };
        let Some(path) = sh
            .db
            .downloaded_file(&Cuid::from(id.to_string()))
            .ok()
            .flatten()
            .map(|name| crate::data::downloads::downloads_dir().join(name))
            .filter(|path| path.exists())
        else {
            return;
        };

        let mut audio = audio_info(
            &sh.db,
            &Cuid::from(id.to_string()),
            &sh.config.get().servers.stream,
            None,
            Some(&path),
        );
        let input = PlaybackInput::File(path.to_string_lossy().into_owned());
        let token = self.load_token;
        let lufs = self.current_lufs;
        let volume = self.volume;
        let eq_settings = sh.config.get().playback.equalizer.clone();
        let equalizer = self.equalizer.clone();
        let visualizer_state = self.visualizer_state.clone();
        let existing_mixer = self.existing_mixer();
        let executor = sh.executor.clone();

        let sh = sh.clone();
        executor
            .clone()
            .spawn(async move {
                let prepared = executor
                    .spawn(async move {
                        State::prepare_playback(
                            input,
                            lufs,
                            volume,
                            eq_settings,
                            equalizer,
                            visualizer_state,
                            existing_mixer,
                        )
                    })
                    .await;
                let prepared = match prepared {
                    Ok(prepared) => prepared,
                    Err(e) => {
                        error!("Failed to switch to the downloaded file: {:#}", e);
                        return;
                    }
                };
                let mut playback = sh.state.lock();
                if playback.load_token != token
                    || playback.current_file.as_deref() != Some(streamed.as_str())
                    || playback.loading
                    || playback.recovering
                    || playback.scrubbing
                    || playback.device_lost()
                {
                    return;
                }
                let position = playback.get_position();
                let was_playing = !playback.paused;
                playback.retire_sink(&sh);
                if let Some(device) = prepared._device {
                    if let Some(old) = playback._device.replace(device) {
                        sh.executor.spawn(async move { drop(old) }).detach();
                    }
                    playback.mixer = Some(prepared.mixer);
                    if let Some(lost) = prepared.device_lost {
                        playback.device_lost = lost;
                    }
                }
                prepared
                    .gain
                    .set_volume(Self::compute_log_volume(playback.volume));
                prepared.norm.set(normalization_gain(playback.current_lufs));
                playback.sink = Some(prepared.sink);
                playback.gain = Some(prepared.gain);
                playback.norm = Some(prepared.norm);
                playback.current_file = Some(prepared.current_file);
                audio.signal = Some(prepared.signal);
                playback.audio = Some(audio);
                playback.broken = prepared.broken;
                playback.resume_at(position, was_playing, &sh);
                debug!("Switched to the downloaded file at {:.1}s", position);
            })
            .detach();
    }

    fn existing_mixer(&self) -> Option<ExistingMixer> {
        self._device.as_ref().map(|d| ExistingMixer {
            mixer: d.mixer().clone(),
        })
    }

    async fn wait_silent(executor: &Executor, gain: Option<&GainControl>) {
        let Some(gain) = gain else {
            return;
        };
        let started = Instant::now();
        while !gain.is_silent() && started.elapsed() < SILENCE_TIMEOUT {
            executor.timer(SILENCE_POLL).await;
        }
    }

    fn retire_sink(&mut self, sh: &Arc<Shared>) {
        let sink = self.sink.take();
        self.silence = None;
        self.norm = None;
        self.upcoming = None;
        *self.pending_seek.lock() = None;
        let gain = self.gain.take();
        if let Some(gain) = &gain {
            gain.set_muted(true);
        }
        if let Some(sink) = sink {
            let executor = sh.executor.clone();
            let timer = executor.clone();
            executor
                .spawn(async move {
                    Self::wait_silent(&timer, gain.as_deref()).await;
                    drop(sink);
                })
                .detach();
        }
    }

    fn hold(&mut self, sh: &Arc<Shared>, position: f32) {
        self.retire_sink(sh);
        self.current_file = None;
        self.paused = true;
        self.interrupted = Some(position);
        sh.report_state(PlaybackState::Paused);
        sh.notify(BackgroundUiEvent::QueueChanged);
    }

    fn play(&mut self, sh: &Arc<Shared>) {
        if let Some(position) = self.interrupted {
            if !self.loading {
                self.start_at = Some(position);
                self.play_queue(sh);
            }
            return;
        }
        if self.paused
            && let Some(sink) = &self.sink
        {
            self.pause_token = self.pause_token.wrapping_add(1);
            sink.play();
            if let Some(gain) = &self.gain {
                gain.set_muted(false);
            }
            self.paused = false;
            debug!("Started playback");

            sh.report_state(PlaybackState::Playing);
        }
    }

    fn pause(&mut self, sh: &Arc<Shared>) {
        if !self.paused && self.sink.is_some() {
            if let Some(gain) = &self.gain {
                gain.set_muted(true);
            }
            self.paused = true;
            self.pause_token = self.pause_token.wrapping_add(1);
            let token = self.pause_token;
            let gain = self.gain.clone();
            let task_sh = sh.clone();
            sh.executor
                .spawn(async move {
                    Self::wait_silent(&task_sh.executor, gain.as_deref()).await;
                    let playback = task_sh.state.lock();
                    if playback.pause_token == token
                        && playback.paused
                        && let Some(sink) = &playback.sink
                    {
                        sink.pause();
                    }
                })
                .detach();
            debug!("Paused playback");

            sh.report_state(PlaybackState::Paused);
        }
    }

    fn stop(&mut self, sh: &Arc<Shared>) {
        let song_id = sh.queue.get_current_song_id();
        if song_id.is_some() {
            self.log_event(sh, EventType::Stop, song_id);
        }

        self.load_token = self.load_token.wrapping_add(1);
        self.loading = false;
        self.interrupted = None;

        self.retire_sink(sh);
        self.current_file = None;
        self.current_lufs = None;
        self.audio = None;
        self.paused = true;
        *self.visualizer_state.bands.lock() = [0.0; 4];

        sh.queue.clear();
        sh.queue.set_current_playlist_id(None);
        sh.notify(BackgroundUiEvent::QueueChanged);

        sh.report_state(PlaybackState::Stopped);
        if let Some(controls) = sh.controls.get() {
            controls.clear_song();
        }

        debug!("Stopped playback and cleared queue");
    }

    fn play_pause(&mut self, sh: &Arc<Shared>) {
        if self.paused {
            let song_id = sh.queue.get_current_song_id();
            self.play(sh);
            if !self.paused {
                self.log_event(sh, EventType::Resume, song_id);
            }
        } else {
            let song_id = sh.queue.get_current_song_id();
            self.pause(sh);
            if self.paused {
                self.log_event(sh, EventType::Pause, song_id);
            }
        }
    }

    fn seek(&mut self, position: f32, sh: &Arc<Shared>) -> Result<()> {
        if self.seek_raw(position, false)? {
            let song_id = sh.queue.get_current_song_id();
            self.log_event(sh, EventType::Seek, song_id);
        }
        Ok(())
    }

    fn seek_raw(&mut self, position: f32, resume: bool) -> Result<bool> {
        if self.interrupted.is_some() {
            self.interrupted = Some(position.max(0.0));
            return Ok(false);
        }
        if self.loading || self.device_lost() {
            return Ok(false);
        }
        let Some(sink) = self.sink.clone() else {
            return Ok(false);
        };
        if sink.empty() {
            return Ok(false);
        }
        let position = position.max(0.0);
        self.seek_generation = self.seek_generation.wrapping_add(1);
        *self.pending_seek.lock() = Some((self.seek_generation, position));
        let job = SeekJob {
            sink,
            gain: self.gain.clone(),
            position,
            resume,
            generation: self.seek_generation,
            pending: self.pending_seek.clone(),
        };
        if seek_sender().send(job).is_err() {
            *self.pending_seek.lock() = None;
            return Ok(false);
        }
        Ok(true)
    }

    fn scrub(&mut self, position: f32, sh: &Arc<Shared>) {
        if !self.scrubbing {
            self.scrubbing = true;
            self.scrub_resume = !self.paused;
        }
        if self
            .last_scrub
            .is_some_and(|last| last.elapsed() < SCRUB_INTERVAL)
        {
            return;
        }
        self.last_scrub = Some(Instant::now());
        if self.seek_raw(position, false).unwrap_or(false) && self.scrub_resume {
            self.play_scrub_snippet(sh);
        }
    }

    fn play_scrub_snippet(&mut self, sh: &Arc<Shared>) {
        let (Some(sink), Some(gain)) = (&self.sink, self.gain.clone()) else {
            return;
        };
        self.pause_token = self.pause_token.wrapping_add(1);
        let token = self.pause_token;
        sink.play();
        gain.set_muted(false);

        let sh = sh.clone();
        sh.executor
            .clone()
            .spawn(async move {
                sh.executor.timer(SCRUB_SNIPPET).await;
                let held = {
                    let playback = sh.state.lock();
                    let held = playback.pause_token == token && playback.scrubbing;
                    if held {
                        gain.set_muted(true);
                    }
                    held
                };
                if !held {
                    return;
                }
                Self::wait_silent(&sh.executor, Some(gain.as_ref())).await;
                let playback = sh.state.lock();
                if playback.pause_token == token
                    && playback.scrubbing
                    && let Some(sink) = &playback.sink
                {
                    sink.pause();
                }
            })
            .detach();
    }

    fn finish_scrub(&mut self, position: f32, sh: &Arc<Shared>) -> Result<()> {
        let resume = self.scrubbing && self.scrub_resume;
        self.scrubbing = false;
        self.scrub_resume = false;
        self.last_scrub = None;
        self.pause_token = self.pause_token.wrapping_add(1);

        let seeked = self.seek_raw(position, resume)?;
        if resume
            && !seeked
            && let Some(sink) = &self.sink
        {
            sink.play();
            if let Some(gain) = &self.gain {
                gain.set_muted(false);
            }
        }
        if seeked {
            let song_id = sh.queue.get_current_song_id();
            self.log_event(sh, EventType::Seek, song_id);
        }
        self.adopt_download(sh);
        Ok(())
    }

    fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        let log_volume = Self::compute_log_volume(self.volume);

        if let Some(gain) = &self.gain {
            gain.set_volume(log_volume);
        }

        debug!("Volume: {:.2} (log: {:.2})", self.volume, log_volume);
    }

    fn get_playing(&self) -> bool {
        !self.paused
    }

    fn is_scrubbing(&self) -> bool {
        self.scrubbing
    }

    fn get_loading(&self) -> bool {
        self.loading
    }

    fn get_position(&self) -> f32 {
        if let Some((_, position)) = *self.pending_seek.lock() {
            return position;
        }
        if let Some(sink) = &self.sink {
            let buffering = self
                .silence
                .as_ref()
                .map_or(Duration::ZERO, Silence::elapsed);
            sink.get_pos().saturating_sub(buffering).as_secs_f32()
        } else {
            self.interrupted
                .or(self.resume.map(|(position, _)| position))
                .unwrap_or(0.0)
        }
    }

    fn output_ready(&self) -> bool {
        self.sink.is_some() && !self.recovering && !self.device_lost()
    }

    fn empty(&self) -> bool {
        self.sink.as_ref().is_none_or(|s| s.empty())
    }

    fn apply_eq_settings(&mut self, gains: &[f32], q_values: &[f32]) {
        let mut eq = self.equalizer.lock();
        for i in 0..10.min(gains.len()).min(q_values.len()) {
            eq.set_gain(i, gains[i]);
            eq.set_q(i, q_values[i]);
        }
        debug!("Applied EQ settings");
    }

    fn set_eq_enabled(&mut self, enabled: bool) {
        if !enabled {
            let mut eq = self.equalizer.lock();
            for i in 0..10 {
                eq.set_gain(i, 0.0);
            }
        }
        debug!("EQ {}", if enabled { "enabled" } else { "disabled" });
    }

    fn apply_config(&mut self, config: &Config) {
        let settings = config.get();
        self.volume = settings.playback.volume;

        let mut eq = self.equalizer.lock();
        eq.apply_settings(&settings.playback.equalizer);

        self.visualizer_state
            .set_enabled(settings.appearance.visualizer);
        self.visualizer_state
            .set_tap_enabled(settings.appearance.spectrum.enabled);

        debug!("Applied config to playback");
    }

    fn play_queue(&mut self, sh: &Arc<Shared>) {
        let song_id = sh.queue.get_current_song_id();
        debug!("play_queue requested: current_song_id={:?}", song_id);
        if let Some(song_id) = song_id {
            self.load_song_by_id(sh, song_id);
        }
    }

    fn follow_upcoming(&mut self, sh: &Arc<Shared>) {
        if self.loading || self.recovering || self.device_lost() || self.sink.is_none() {
            return;
        }
        if self.commit_upcoming(sh) {
            return;
        }
        let wanted = sh.queue.upcoming();
        if self
            .upcoming
            .as_ref()
            .is_some_and(|upcoming| Some(upcoming.id()) != wanted.as_ref())
        {
            if let Some(Upcoming::Queued(queued)) = &self.upcoming
                && !queued.handoff.cancel()
            {
                return;
            }
            self.upcoming = None;
        }
        let Some(wanted) = wanted else {
            return;
        };
        match self.upcoming.take() {
            None => self.prepare_upcoming(sh, wanted),
            Some(Upcoming::Ready(ready)) => self.upcoming = Some(self.queue_upcoming(sh, ready)),
            Some(Upcoming::Queued(mut queued)) => {
                queued.played = self.get_position();
                self.upcoming = Some(Upcoming::Queued(queued));
            }
            other => self.upcoming = other,
        }
    }

    fn prepare_upcoming(&mut self, sh: &Arc<Shared>, song_id: Cuid) {
        if self.get_position() < PRELOAD_AFTER {
            return;
        }
        self.upcoming = Some(Upcoming::Preparing(song_id.clone()));
        let token = self.load_token;
        let quality = sh.config.get().servers.stream.clone();
        let sh = sh.clone();
        sh.executor
            .clone()
            .spawn(async move {
                let db = sh.db.clone();
                let notifier = sh.notifier.clone();
                let id = song_id.clone();
                let ready = sh
                    .executor
                    .spawn(async move {
                        let Some(song) = db.get_song(&id)? else {
                            return Ok(None);
                        };
                        let Some((input, audio)) =
                            State::open_input(&db, &song, &quality, notifier, true)?
                        else {
                            return Ok(None);
                        };
                        let decoded = State::decode(input)?;
                        anyhow::Ok(Some(Box::new(Ready {
                            song,
                            decoded,
                            audio,
                        })))
                    })
                    .await;
                let ready = ready.unwrap_or_else(|e| {
                    debug!("could not preload the next song: {e:#}");
                    None
                });
                let mut playback = sh.state.lock();
                if playback.load_token != token
                    || !matches!(&playback.upcoming, Some(Upcoming::Preparing(id)) if *id == song_id)
                {
                    return;
                }
                playback.upcoming = Some(match ready {
                    Some(ready) => Upcoming::Ready(ready),
                    None => Upcoming::Failed(song_id),
                });
            })
            .detach();
    }

    fn queue_upcoming(&mut self, sh: &Arc<Shared>, ready: Box<Ready>) -> Upcoming {
        let played = self.get_position();
        let remaining = sh
            .queue
            .get_current_song()
            .filter(|song| song.duration > 0)
            .map(|song| song.duration as f32 / 1000.0 - played);
        let reusable = self.existing_mixer().is_some();
        if self.scrubbing || !reusable || remaining.is_none_or(|left| left > QUEUE_WINDOW) {
            return Upcoming::Ready(ready);
        }
        let (Some(sink), Some(gain)) = (&self.sink, &self.gain) else {
            return Upcoming::Ready(ready);
        };
        let Ready {
            song,
            decoded,
            mut audio,
        } = *ready;
        let silence = decoded.source.silence();
        let equalized = EqualizerSource::new(decoded.source, self.equalizer.clone());
        let visualized = VisualizerSource::new(equalized, self.visualizer_state.clone());
        let norm = Normalization::new(normalization_gain(song.lufs));
        let handoff = Arc::new(HandoffState::default());
        let source = GainSource::new(visualized, gain.clone(), norm.clone()).continuing();
        sink.append(Handoff::new(source, handoff.clone()));
        audio.signal = Some(decoded.signal);
        Upcoming::Queued(Box::new(Queued {
            current_file: decoded.path,
            lufs: song.lufs,
            song,
            audio,
            silence,
            norm,
            handoff,
            played,
            broken: decoded.broken,
        }))
    }

    fn commit_upcoming(&mut self, sh: &Arc<Shared>) -> bool {
        if !matches!(&self.upcoming, Some(Upcoming::Queued(queued)) if queued.handoff.started()) {
            return false;
        }
        let Some(Upcoming::Queued(queued)) = self.upcoming.take() else {
            return false;
        };
        if sh.queue.upcoming().as_ref() != Some(&queued.song.id) {
            self.step(sh, Queue::next);
            return true;
        }
        let previous = sh.queue.get_current_song_id();
        self.log_event_at(sh, EventType::Stop, previous, queued.played);
        sh.queue.next();

        let song = queued.song;
        self.current_file = Some(queued.current_file);
        self.current_lufs = queued.lufs;
        self.audio = Some(queued.audio);
        self.silence = Some(queued.silence);
        self.norm = Some(queued.norm);
        self.broken = queued.broken;
        sh.queue
            .set_current_song_cache(song.id.clone(), song.clone());
        self.refresh_normalization(sh);
        self.log_event(sh, EventType::Play, Some(song.id.clone()));
        if let Some(controls) = sh.controls.get() {
            controls.song_changed(song);
        }
        sh.notify(BackgroundUiEvent::QueueChanged);
        self.adopt_download(sh);
        true
    }

    fn step(&mut self, sh: &Arc<Shared>, pick: impl FnOnce(&Queue) -> Option<Cuid>) {
        self.commit_upcoming(sh);
        let current = sh.queue.get_current_song_id();
        if current.is_some() {
            self.log_event(sh, EventType::Stop, current);
        }
        if let Some(song_id) = pick(&sh.queue) {
            self.load_song_by_id(sh, song_id);
        } else {
            self.interrupted = None;
            self.retire_sink(sh);
            self.paused = true;
            sh.report_state(PlaybackState::Paused);
        }
        sh.notify(BackgroundUiEvent::QueueChanged);
    }

    fn next(&mut self, sh: &Arc<Shared>) {
        self.step(sh, Queue::next_manual);
    }

    fn advance_auto(&mut self, sh: &Arc<Shared>) {
        let position = self.get_position();
        if self.broken.load(Ordering::SeqCst) {
            self.hold(sh, position);
            report_failure("the stream was interrupted");
            return;
        }
        let streamed = self
            .current_file
            .as_deref()
            .is_some_and(|file| file.starts_with("remote:"));
        let ended_early = streamed
            && sh.queue.get_current_song().is_some_and(|song| {
                song.duration > 0 && position + EARLY_END_MARGIN < song.duration as f32 / 1000.0
            });
        if ended_early {
            debug!("stream ended early at {position:.1}s, holding instead of skipping");
            self.hold(sh, position);
            report_failure("the stream ended early");
            return;
        }
        self.step(sh, Queue::next);
    }

    fn previous(&mut self, sh: &Arc<Shared>) {
        self.step(sh, Queue::previous_manual);
    }

    fn log_event(&self, sh: &Arc<Shared>, event_type: EventType, song_id: Option<Cuid>) {
        self.log_event_at(sh, event_type, song_id, self.get_position());
    }

    fn log_event_at(
        &self,
        sh: &Arc<Shared>,
        event_type: EventType,
        song_id: Option<Cuid>,
        position: f32,
    ) {
        let Some(song_id) = song_id else {
            return;
        };
        let record = EventRecord {
            event_type,
            song_id,
            playlist_id: sh.queue.current_playlist_id(),
            position: (position * 1000.0) as i64,
            unix_seconds: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64()),
            background_ui: sh.notifier.clone(),
        };
        let tx = EVENT_TX.get_or_init(|| {
            let db = sh.db.clone();
            let (tx, rx) = std::sync::mpsc::channel::<EventRecord>();
            std::thread::spawn(move || {
                for record in rx {
                    let result = db.insert_event(
                        record.event_type,
                        &record.song_id,
                        record.playlist_id.as_ref(),
                        Some(record.position),
                        record.unix_seconds,
                    );
                    match result {
                        Ok(()) => {
                            if matches!(record.event_type, EventType::Play)
                                && let Some(background_ui) = record.background_ui
                            {
                                background_ui.notify(BackgroundUiEvent::HomeDataChanged);
                            }
                        }
                        Err(e) => error!("Failed to insert event: {}", e),
                    }
                }
            });
            tx
        });
        if tx.send(record).is_err() {
            error!("Event writer stopped");
        }
    }

    fn compute_log_volume(volume: f32) -> f32 {
        let mut amplitude = volume;
        if amplitude > 0.0 && amplitude < 1.0 {
            amplitude = f32::exp(6.908 * volume) / 1000.0;
            if volume < 0.1 {
                amplitude *= volume * 10.0;
            }
        }
        amplitude
    }
}

const OUTPUT_RATE: NonZero<u32> = NonZero::new(48_000).unwrap();
const OUTPUT_CHANNELS: NonZero<u16> = NonZero::new(2).unwrap();

fn open_output(lost: Arc<AtomicBool>) -> Result<MixerDeviceSink, rodio::DeviceSinkError> {
    let callback = stream_error_callback(lost);
    let mut device = DeviceSinkBuilder::from_default_device()
        .and_then(|b| {
            b.with_sample_rate(OUTPUT_RATE)
                .with_channels(OUTPUT_CHANNELS)
                .with_error_callback(callback.clone())
                .open_stream()
        })
        .or_else(|_| {
            DeviceSinkBuilder::from_default_device().and_then(|b| {
                b.with_error_callback(callback.clone())
                    .open_sink_or_fallback()
            })
        })?;
    device.log_on_drop(false);
    Ok(device)
}

fn stream_error_callback(
    lost: Arc<AtomicBool>,
) -> impl FnMut(rodio::CpalError) + Clone + Send + 'static {
    move |err| {
        if matches!(
            err.kind(),
            rodio::CpalErrorKind::DeviceChanged | rodio::CpalErrorKind::RealtimeDenied
        ) {
            debug!("audio stream notice: {err}");
            return;
        }
        error!("audio stream error: {err}");
        lost.store(true, Ordering::SeqCst);
    }
}
