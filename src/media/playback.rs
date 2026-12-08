use super::equalizer::{Equalizer, EqualizerSource};
use super::gain::{GainControl, GainSource};
use super::queue::Queue;
use super::read_ahead::{ReadAhead, Silence};
use crate::data::config::{Config, EqualizerSettings};
use crate::data::db::Database;
use crate::data::models::{Cuid, EventType};
use crate::data::sync::SyncManager;
use crate::media::controller::{MediaController, PlaybackState};
use crate::media::visualizer::{VisualizerSource, VisualizerState};
use crate::ui::components::context_menu::{BackgroundUiEvent, BackgroundUiNotifier, QueueChanged};
use anyhow::{Context, Result};
use gpui::{App, AsyncApp, BackgroundExecutor, BorrowAppContext, Global};
use parking_lot::Mutex;
use rodio::mixer::Mixer;
use rodio::source::Source;
use rodio::{DeviceSinkBuilder, MixerDeviceSink, Player as Sink};
use std::num::NonZero;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::status::StatusColor;
use crate::ui::layout::navbar;
use tokio::sync::mpsc;
use tracing::{debug, error};

const REMOTE_PLAYBACK_STATUS: &str = "playback.error";
const STREAM_FAILED: &str = "Could not stream this song";

enum PlaybackInput {
    File(String),
    Remote(crate::data::streaming::RemoteReader, String),
}

const DEFAULT_TARGET_LUFS: f32 = -14.0;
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
    sample_rate: NonZero<u32>,
    channels: NonZero<u16>,
}

struct PreparedPlayback {
    _device: Option<MixerDeviceSink>,
    mixer: Mixer,
    sink: Arc<Sink>,
    gain: Arc<GainControl>,
    current_file: String,
    lufs: Option<f32>,
    device_lost: Option<Arc<AtomicBool>>,
    silence: Option<Silence>,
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

pub struct Playback {
    _device: Option<MixerDeviceSink>,
    mixer: Option<Mixer>,
    sink: Option<Arc<Sink>>,
    silence: Option<Silence>,
    pending_seek: PendingSeek,
    seek_generation: u64,
    gain: Option<Arc<GainControl>>,
    equalizer: Arc<Mutex<Equalizer>>,
    volume: f32,
    paused: bool,
    current_file: Option<String>,
    current_lufs: Option<f32>,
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
}

impl Global for Playback {}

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
    fn compute_normalization_gain_for(current_lufs: Option<f32>) -> f32 {
        if let Some(lufs) = current_lufs {
            let gain_db = (DEFAULT_TARGET_LUFS - lufs).clamp(-12.0, 12.0);
            let linear_gain = 10.0f32.powf(gain_db / 20.0);
            debug!("Normalization: LUFS {:.2}, gain {:.2} dB", lufs, gain_db);
            return linear_gain;
        }
        1.0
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
        let mut silence = None;
        let (source, path): (Box<dyn Source + Send>, String) = match input {
            PlaybackInput::File(path) => (
                Box::new(
                    crate::data::metadata::open_decoder(&path)
                        .with_context(|| format!("Failed to decode audio file: {:?}", path))?,
                ),
                path,
            ),
            PlaybackInput::Remote(reader, label) => {
                let decoder = crate::data::metadata::open_remote_decoder(reader)
                    .context("Failed to decode the streamed audio")?;
                let buffered = ReadAhead::new(decoder).context("could not buffer the stream")?;
                silence = Some(buffered.silence());
                (Box::new(buffered), label)
            }
        };
        let sample_rate = source.sample_rate();
        let channels = source.channels();

        debug!("Audio file: {:?}Hz, {:?} channels", sample_rate, channels);

        let reusable = existing_mixer
            .filter(|m| m.sample_rate == sample_rate && m.channels == channels)
            .map(|m| m.mixer);

        let (new_device, mixer, lost) = if let Some(m) = reusable {
            (None, m, None)
        } else {
            let lost = Arc::new(AtomicBool::new(false));
            let callback = stream_error_callback(lost.clone());
            let mut device = DeviceSinkBuilder::from_default_device()
                .and_then(|b| {
                    b.with_sample_rate(sample_rate)
                        .with_channels(channels)
                        .with_error_callback(callback.clone())
                        .open_stream()
                })
                .or_else(|_| {
                    DeviceSinkBuilder::from_default_device().and_then(|b| {
                        b.with_error_callback(callback.clone())
                            .open_sink_or_fallback()
                    })
                })
                .context("Failed to open audio device")?;
            device.log_on_drop(false);
            let m = device.mixer().clone();
            (Some(device), m, Some(lost))
        };

        let sink = Sink::connect_new(&mixer);

        let sample_rate_u32: u32 = sample_rate.get();
        *equalizer.lock() = Equalizer::from_settings(sample_rate_u32, &eq_settings);

        let eq_source = EqualizerSource::new(source, equalizer.clone());
        let visualized = VisualizerSource::new(eq_source, visualizer_state);
        let gain_control = GainControl::new(Self::compute_log_volume(volume), true);
        gain_control.set_norm(Self::compute_normalization_gain_for(lufs));
        let smoothed = GainSource::new(visualized, gain_control.clone());

        sink.append(smoothed);
        sink.pause();

        Ok(PreparedPlayback {
            _device: new_device,
            mixer,
            sink: Arc::new(sink),
            gain: gain_control,
            current_file: path,
            lufs,
            device_lost: lost,
            silence,
        })
    }

    pub fn replace_current_song(&mut self, remapped: &[(Cuid, Cuid)]) {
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

    pub fn refresh_normalization(&mut self, cx: &App) {
        if self.current_lufs.is_some() {
            return;
        }
        let (Some(gain), Some(id)) = (
            self.gain.clone(),
            cx.global::<Queue>().get_current_song_id(),
        ) else {
            return;
        };
        let lufs = cx
            .global::<Database>()
            .get_song(&id)
            .ok()
            .flatten()
            .and_then(|song| song.lufs);
        if let Some(lufs) = lufs {
            self.current_lufs = Some(lufs);
            gain.set_norm(Self::compute_normalization_gain_for(Some(lufs)));
        }
    }

    fn load_song_by_id(&mut self, cx: &mut App, song_id: Cuid) {
        self.load_song(cx, song_id, true);
    }

    fn load_song(&mut self, cx: &mut App, song_id: Cuid, may_resync: bool) {
        let db = cx.global::<Database>().clone();
        let config = cx.global::<Config>().clone();
        let eq_settings = config.get().playback.equalizer.clone();
        let equalizer = self.equalizer.clone();
        let visualizer_state = self.visualizer_state.clone();
        let volume = self.volume;
        let stream_quality = config.get().servers.stream.clone();
        let executor = cx.background_executor().clone();
        let notifier = cx.try_global::<BackgroundUiNotifier>().cloned();

        self.load_token = self.load_token.wrapping_add(1);
        let token = self.load_token;
        self.loading = true;
        self.retire_sink(cx);
        let existing_mixer = if self.device_lost() {
            None
        } else {
            self.existing_mixer()
        };

        cx.spawn(async move |cx| {
            let stream_db = db.clone();
            let stream_song = song_id.clone();
            let stream_quality = stream_quality.clone();
            let retry_song = song_id.clone();
            let song = executor.spawn(async move { db.get_song(&song_id) }).await;

            let Some(song) = song.ok().flatten() else {
                cx.update(|cx| {
                    cx.update_global::<Playback, _>(|playback, _cx| {
                        if playback.load_token == token {
                            playback.loading = false;
                            if !may_resync {
                                navbar::status().set(
                                    REMOTE_PLAYBACK_STATUS,
                                    "This song is no longer on the server".to_string(),
                                    None,
                                    StatusColor::Warning,
                                );
                            }
                        }
                    });
                });
                return;
            };

            let lufs = song.lufs;
            let local = song
                .file_path
                .clone()
                .filter(|path| std::path::Path::new(path).exists());

            let prepared = executor
                .spawn(async move {
                    let downloaded = stream_db
                        .downloaded_file(&stream_song)
                        .ok()
                        .flatten()
                        .map(|name| crate::data::downloads::downloads_dir().join(name))
                        .filter(|path| path.exists());
                    let input = match (local, downloaded) {
                        (Some(path), _) => PlaybackInput::File(path),
                        (None, Some(path)) => {
                            PlaybackInput::File(path.to_string_lossy().into_owned())
                        }
                        (None, None) => {
                            let reader = crate::data::streaming::open_remote(
                                &stream_db,
                                &stream_song,
                                &stream_quality,
                            )
                            .context(STREAM_FAILED)?;
                            if lufs.is_none() {
                                crate::data::loudness::measure_when_streamed(
                                    &reader,
                                    stream_db.clone(),
                                    stream_song.clone(),
                                    notifier,
                                );
                            }
                            PlaybackInput::Remote(reader, format!("remote:{stream_song}"))
                        }
                    };
                    Playback::prepare_playback(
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
                    error!("Failed to open track: {:#}", e);
                    if may_resync && e.to_string() == STREAM_FAILED {
                        let sync = cx.update(|cx| {
                            if cx.global::<Playback>().load_token != token {
                                return None;
                            }
                            let sync = cx.try_global::<SyncManager>()?.clone();
                            navbar::status().set(
                                REMOTE_PLAYBACK_STATUS,
                                "Syncing with the server".to_string(),
                                None,
                                StatusColor::Accent,
                            );
                            Some(sync.sync_task(cx.global::<Database>().clone(), false))
                        });
                        if let Some(sync) = sync {
                            sync.await;
                            cx.update(|cx| {
                                cx.update_global::<Playback, _>(|playback, cx| {
                                    if playback.load_token == token {
                                        playback.load_song(cx, retry_song, false);
                                    }
                                });
                            });
                            return;
                        }
                    }
                    cx.update(|cx| {
                        cx.update_global::<Playback, _>(|playback, _cx| {
                            if playback.load_token == token {
                                playback.loading = false;
                                navbar::status().set(
                                    REMOTE_PLAYBACK_STATUS,
                                    format!("Could not play this song: {e}"),
                                    None,
                                    StatusColor::Warning,
                                );
                            }
                        });
                    });
                    return;
                }
            };

            debug!("Track prepared, applying to playback state");
            navbar::status().clear(REMOTE_PLAYBACK_STATUS);

            cx.update(|cx| {
                debug!("Inside cx.update");
                let mut applied = false;
                cx.update_global::<Playback, _>(|playback, cx| {
                    debug!("load_token: {}, token: {}", playback.load_token, token);
                    if playback.load_token != token {
                        debug!("Token mismatch, skipping");
                        return;
                    }

                    if let Some(device) = prepared._device {
                        if let Some(old) = playback._device.replace(device) {
                            cx.background_executor()
                                .spawn(async move { drop(old) })
                                .detach();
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
                    playback.current_file = Some(prepared.current_file);
                    playback.current_lufs = prepared.lufs;
                    playback.paused = true;
                    playback.loading = false;
                    debug!("Calling play()");
                    playback.play(cx);
                    applied = true;
                    debug!("Song applied to playback");
                    playback.log_event(cx, EventType::Play, Some(song.id.clone()));
                    playback.adopt_download(cx);
                });

                if !applied {
                    debug!("Song not applied (token mismatch)");
                    return;
                }

                cx.update_global::<Queue, _>(|queue, _cx| {
                    queue.set_current_song_cache(song.id.clone(), song.clone());
                });

                debug!("Song cached in queue");

                if let Some(mc) = cx.try_global::<MediaController>().cloned() {
                    cx.background_executor()
                        .spawn(async move {
                            mc.update_song(song).await.ok();
                        })
                        .detach();
                }
            });

            debug!("cx.update completed");
        })
        .detach();
    }

    fn new() -> Result<Self> {
        let equalizer = Arc::new(Mutex::new(Equalizer::new(44100, 2)));

        Ok(Self {
            _device: None,
            mixer: None,
            sink: None,
            silence: None,
            pending_seek: Arc::default(),
            seek_generation: 0,
            gain: None,
            equalizer,
            volume: 0.5,
            paused: true,
            current_file: None,
            current_lufs: None,
            pause_token: 0,
            last_scrub: None,
            scrubbing: false,
            scrub_resume: false,
            visualizer_state: VisualizerState::default(),
            command_rx: None,
            load_token: 0,
            loading: false,
            device_lost: Arc::new(AtomicBool::new(false)),
            recover_attempt: None,
            recovering: false,
            resume: None,
        })
    }

    pub fn init(cx: &mut App) -> Result<()> {
        let (tx, rx) = mpsc::unbounded_channel();
        PLAYBACK_CMD_TX.set(tx).ok();

        let mut playback = Self::new()?;
        playback.command_rx = Some(rx);
        let config = cx.global::<Config>();
        playback.apply_config(config);
        cx.set_global(playback);

        Self::start_command_processor(cx);

        Ok(())
    }

    pub fn get_command_sender(_cx: &App) -> mpsc::UnboundedSender<PlaybackCommand> {
        PLAYBACK_CMD_TX
            .get()
            .expect("Playback not initialized")
            .clone()
    }

    fn start_command_processor(cx: &mut App) {
        let mut rx = cx.update_global::<Playback, _>(|playback, _cx| {
            playback
                .command_rx
                .take()
                .expect("command_rx already taken; start_command_processor called twice")
        });

        cx.spawn(async move |cx| {
            while let Some(cmd) = rx.recv().await {
                cx.update(|cx| match cmd {
                    PlaybackCommand::PlayPause => {
                        cx.update_global::<Playback, _>(|playback, cx| {
                            playback.play_pause(cx);
                        });
                    }
                    PlaybackCommand::Play => {
                        cx.update_global::<Playback, _>(|playback, cx| {
                            playback.play(cx);
                        });
                    }
                    PlaybackCommand::Pause => {
                        cx.update_global::<Playback, _>(|playback, cx| {
                            playback.pause(cx);
                        });
                    }
                    PlaybackCommand::Stop => {
                        cx.update_global::<Playback, _>(|playback, cx| {
                            playback.stop(cx);
                        });
                    }
                    PlaybackCommand::Next => {
                        cx.update_global::<Playback, _>(|playback, cx| {
                            playback.next(cx);
                        });
                    }
                    PlaybackCommand::Previous => {
                        cx.update_global::<Playback, _>(|playback, cx| {
                            playback.previous(cx);
                        });
                    }
                    PlaybackCommand::Seek(position) => {
                        cx.update_global::<Playback, _>(|playback, cx| {
                            playback.seek(position, cx).ok();
                        });
                    }
                });
            }
        })
        .detach();
    }

    pub fn device_lost(&self) -> bool {
        self.device_lost.load(Ordering::SeqCst)
    }

    pub fn recover_device(&mut self, cx: &mut App) {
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
        self.silence = None;
        let old = (self._device.take(), self.mixer.take(), self.sink.take());
        let executor = cx.background_executor().clone();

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
        let eq_settings = cx.global::<Config>().get().playback.equalizer.clone();
        let equalizer = self.equalizer.clone();
        let visualizer_state = self.visualizer_state.clone();
        let db = cx.global::<Database>().clone();
        let stream_quality = cx.global::<Config>().get().servers.stream.clone();

        cx.spawn(async move |cx| {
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
                    Playback::prepare_playback(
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

            cx.update(|cx| {
                cx.update_global::<Playback, _>(|playback, cx| {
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
                            if let Some(lost) = prepared.device_lost {
                                playback.device_lost = lost;
                            }
                            playback.recover_attempt = None;
                            let (position, was_playing) =
                                playback.resume.take().unwrap_or((0.0, false));
                            playback.resume_at(position, was_playing, cx);
                            playback.recovering = false;
                            playback.adopt_download(cx);
                            debug!("Recovered audio device at {:.1}s", position);
                        }
                        Err(e) => error!("Failed to recover audio device: {:#}", e),
                    }
                });
            });
        })
        .detach();
    }

    fn resume_at(&mut self, position: f32, was_playing: bool, cx: &mut App) {
        self.paused = true;
        let resumes_after_seek =
            self.seek_raw(position, was_playing).unwrap_or(false) && was_playing;
        if resumes_after_seek {
            self.paused = false;
            self.pause_token = self.pause_token.wrapping_add(1);
            if let Some(mc) = cx.try_global::<MediaController>() {
                mc.set_state(PlaybackState::Playing).ok();
            }
        } else if was_playing {
            self.play(cx);
        }
    }

    pub fn adopt_download(&mut self, cx: &mut App) {
        if self.loading || self.recovering || self.device_lost() || self.sink.is_none() {
            return;
        }
        let Some(streamed) = self.current_file.clone() else {
            return;
        };
        let Some(id) = streamed.strip_prefix("remote:") else {
            return;
        };
        let Some(path) = cx
            .global::<Database>()
            .downloaded_file(&Cuid::from(id.to_string()))
            .ok()
            .flatten()
            .map(|name| crate::data::downloads::downloads_dir().join(name))
            .filter(|path| path.exists())
        else {
            return;
        };

        let input = PlaybackInput::File(path.to_string_lossy().into_owned());
        let token = self.load_token;
        let lufs = self.current_lufs;
        let volume = self.volume;
        let eq_settings = cx.global::<Config>().get().playback.equalizer.clone();
        let equalizer = self.equalizer.clone();
        let visualizer_state = self.visualizer_state.clone();
        let existing_mixer = self.existing_mixer();
        let executor = cx.background_executor().clone();

        cx.spawn(async move |cx| {
            let prepared = executor
                .spawn(async move {
                    Playback::prepare_playback(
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
            cx.update(|cx| {
                cx.update_global::<Playback, _>(|playback, cx| {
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
                    playback.retire_sink(cx);
                    if let Some(device) = prepared._device {
                        if let Some(old) = playback._device.replace(device) {
                            cx.background_executor()
                                .spawn(async move { drop(old) })
                                .detach();
                        }
                        playback.mixer = Some(prepared.mixer);
                        if let Some(lost) = prepared.device_lost {
                            playback.device_lost = lost;
                        }
                    }
                    prepared
                        .gain
                        .set_volume(Self::compute_log_volume(playback.volume));
                    prepared
                        .gain
                        .set_norm(Self::compute_normalization_gain_for(playback.current_lufs));
                    playback.sink = Some(prepared.sink);
                    playback.gain = Some(prepared.gain);
                    playback.current_file = Some(prepared.current_file);
                    playback.resume_at(position, was_playing, cx);
                    debug!("Switched to the downloaded file at {:.1}s", position);
                });
            });
        })
        .detach();
    }

    fn existing_mixer(&self) -> Option<ExistingMixer> {
        self._device.as_ref().map(|d| ExistingMixer {
            mixer: d.mixer().clone(),
            sample_rate: d.config().sample_rate(),
            channels: d.config().channel_count(),
        })
    }

    async fn wait_silent(executor: &BackgroundExecutor, gain: Option<&GainControl>) {
        let Some(gain) = gain else {
            return;
        };
        let started = Instant::now();
        while !gain.is_silent() && started.elapsed() < SILENCE_TIMEOUT {
            executor.timer(SILENCE_POLL).await;
        }
    }

    fn retire_sink(&mut self, cx: &App) {
        let sink = self.sink.take();
        self.silence = None;
        *self.pending_seek.lock() = None;
        let gain = self.gain.take();
        if let Some(gain) = &gain {
            gain.set_muted(true);
        }
        if let Some(sink) = sink {
            let executor = cx.background_executor().clone();
            let timer = executor.clone();
            executor
                .spawn(async move {
                    Self::wait_silent(&timer, gain.as_deref()).await;
                    drop(sink);
                })
                .detach();
        }
    }

    pub fn play(&mut self, cx: &mut App) {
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

            if let Some(mc) = cx.try_global::<MediaController>() {
                mc.set_state(PlaybackState::Playing).ok();
            }
        }
    }

    pub fn pause(&mut self, cx: &mut App) {
        if !self.paused && self.sink.is_some() {
            if let Some(gain) = &self.gain {
                gain.set_muted(true);
            }
            self.paused = true;
            self.pause_token = self.pause_token.wrapping_add(1);
            let token = self.pause_token;
            let gain = self.gain.clone();
            cx.spawn(async move |cx| {
                Self::wait_silent(cx.background_executor(), gain.as_deref()).await;
                cx.update(|cx| {
                    cx.update_global::<Playback, _>(|playback, _cx| {
                        if playback.pause_token == token
                            && playback.paused
                            && let Some(sink) = &playback.sink
                        {
                            sink.pause();
                        }
                    });
                });
            })
            .detach();
            debug!("Paused playback");

            if let Some(mc) = cx.try_global::<MediaController>() {
                mc.set_state(PlaybackState::Paused).ok();
            }
        }
    }

    pub fn stop(&mut self, cx: &mut App) {
        let song_id = cx.global::<Queue>().get_current_song_id();
        if song_id.is_some() {
            self.log_event(cx, EventType::Stop, song_id);
        }

        self.load_token = self.load_token.wrapping_add(1);
        self.loading = false;

        self.retire_sink(cx);
        self.current_file = None;
        self.current_lufs = None;
        self.paused = true;
        *self.visualizer_state.bands.lock() = [0.0; 4];

        cx.update_global::<Queue, _>(|queue, _cx| {
            queue.clear();
            queue.current_playlist_id = None;
        });
        cx.set_global(QueueChanged);

        if let Some(mc) = cx.try_global::<MediaController>() {
            mc.set_state(PlaybackState::Stopped).ok();
            mc.clear_song().ok();
        }

        debug!("Stopped playback and cleared queue");
    }

    pub fn play_pause(&mut self, cx: &mut App) {
        if self.paused {
            let song_id = cx.global::<Queue>().get_current_song_id();
            self.play(cx);
            if !self.paused {
                self.log_event(cx, EventType::Resume, song_id);
            }
        } else {
            let song_id = cx.global::<Queue>().get_current_song_id();
            self.pause(cx);
            if self.paused {
                self.log_event(cx, EventType::Pause, song_id);
            }
        }
    }

    pub fn seek(&mut self, position: f32, cx: &App) -> Result<()> {
        if self.seek_raw(position, false)? {
            let song_id = cx.global::<Queue>().get_current_song_id();
            self.log_event(cx, EventType::Seek, song_id);
        }
        Ok(())
    }

    fn seek_raw(&mut self, position: f32, resume: bool) -> Result<bool> {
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

    pub fn scrub(&mut self, position: f32, cx: &mut App) {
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
            self.play_scrub_snippet(cx);
        }
    }

    fn play_scrub_snippet(&mut self, cx: &mut App) {
        let (Some(sink), Some(gain)) = (&self.sink, self.gain.clone()) else {
            return;
        };
        self.pause_token = self.pause_token.wrapping_add(1);
        let token = self.pause_token;
        sink.play();
        gain.set_muted(false);

        cx.spawn(async move |cx| {
            cx.background_executor().timer(SCRUB_SNIPPET).await;
            let held = cx.update(|cx| {
                cx.update_global::<Playback, _>(|playback, _cx| {
                    let held = playback.pause_token == token && playback.scrubbing;
                    if held {
                        gain.set_muted(true);
                    }
                    held
                })
            });
            if !held {
                return;
            }
            Self::wait_silent(cx.background_executor(), Some(gain.as_ref())).await;
            cx.update(|cx| {
                cx.update_global::<Playback, _>(|playback, _cx| {
                    if playback.pause_token == token
                        && playback.scrubbing
                        && let Some(sink) = &playback.sink
                    {
                        sink.pause();
                    }
                });
            });
        })
        .detach();
    }

    pub fn finish_scrub(&mut self, position: f32, cx: &mut App) -> Result<()> {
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
            let song_id = cx.global::<Queue>().get_current_song_id();
            self.log_event(cx, EventType::Seek, song_id);
        }
        self.adopt_download(cx);
        Ok(())
    }

    pub fn set_volume(&mut self, volume: f32, _cx: &mut App) {
        self.volume = volume.clamp(0.0, 1.0);
        let log_volume = Self::compute_log_volume(self.volume);

        if let Some(gain) = &self.gain {
            gain.set_volume(log_volume);
        }

        debug!("Volume: {:.2} (log: {:.2})", self.volume, log_volume);
    }

    pub fn get_volume(&self) -> f32 {
        self.volume
    }

    pub fn get_paused(&self) -> bool {
        self.paused
    }

    pub fn get_playing(&self) -> bool {
        !self.paused
    }

    pub fn is_scrubbing(&self) -> bool {
        self.scrubbing
    }

    pub fn get_loading(&self) -> bool {
        self.loading
    }

    pub fn get_position(&self) -> f32 {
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
            self.resume.map_or(0.0, |(position, _)| position)
        }
    }

    pub fn output_ready(&self) -> bool {
        self.sink.is_some() && !self.recovering && !self.device_lost()
    }

    pub fn empty(&self) -> bool {
        self.sink.as_ref().is_none_or(|s| s.empty())
    }

    pub fn visualizer_state(&self) -> VisualizerState {
        self.visualizer_state.clone()
    }

    pub fn get_spectrum(&self) -> [f32; 4] {
        *self.visualizer_state.bands.lock()
    }

    pub fn apply_eq_settings(&mut self, gains: &[f32], q_values: &[f32]) {
        let mut eq = self.equalizer.lock();
        for i in 0..10.min(gains.len()).min(q_values.len()) {
            eq.set_gain(i, gains[i]);
            eq.set_q(i, q_values[i]);
        }
        debug!("Applied EQ settings");
    }

    pub fn set_eq_enabled(&mut self, enabled: bool) {
        if !enabled {
            let mut eq = self.equalizer.lock();
            for i in 0..10 {
                eq.set_gain(i, 0.0);
            }
        }
        debug!("EQ {}", if enabled { "enabled" } else { "disabled" });
    }

    pub fn apply_config(&mut self, config: &Config) {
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

    pub fn set_visualizer_enabled(&mut self, enabled: bool) {
        self.visualizer_state.set_enabled(enabled);
    }

    pub fn set_spectrum_enabled(&mut self, enabled: bool) {
        self.visualizer_state.set_tap_enabled(enabled);
    }

    pub fn play_queue(&mut self, cx: &mut App) {
        let song_id = cx.update_global::<Queue, _>(|queue, _| queue.get_current_song_id());
        debug!("play_queue requested: current_song_id={:?}", song_id);
        if let Some(song_id) = song_id {
            self.load_song_by_id(cx, song_id);
        }
    }

    pub fn next(&mut self, cx: &mut App) {
        let current = cx.global::<Queue>().get_current_song_id();
        if current.is_some() {
            self.log_event(cx, EventType::Stop, current);
        }
        let song_id = cx.update_global::<Queue, _>(|queue, _| queue.next_manual());
        if let Some(song_id) = song_id {
            self.load_song_by_id(cx, song_id);
        } else {
            self.retire_sink(cx);
            self.paused = true;
            if let Some(mc) = cx.try_global::<MediaController>() {
                mc.set_state(PlaybackState::Paused).ok();
            }
        }
    }

    pub fn advance_auto(&mut self, cx: &mut App) {
        let current = cx.global::<Queue>().get_current_song_id();
        if current.is_some() {
            self.log_event(cx, EventType::Stop, current);
        }
        let song_id = cx.update_global::<Queue, _>(|queue, _| queue.next());
        if let Some(song_id) = song_id {
            self.load_song_by_id(cx, song_id);
        } else {
            self.retire_sink(cx);
            self.paused = true;
            if let Some(mc) = cx.try_global::<MediaController>() {
                mc.set_state(PlaybackState::Paused).ok();
            }
        }
    }

    pub fn previous(&mut self, cx: &mut App) {
        let current = cx.global::<Queue>().get_current_song_id();
        if current.is_some() {
            self.log_event(cx, EventType::Stop, current);
        }
        let song_id = cx.update_global::<Queue, _>(|queue, _| queue.previous_manual());
        if let Some(song_id) = song_id {
            self.load_song_by_id(cx, song_id);
        } else {
            self.retire_sink(cx);
            self.paused = true;
            if let Some(mc) = cx.try_global::<MediaController>() {
                mc.set_state(PlaybackState::Paused).ok();
            }
        }
    }

    pub fn start_monitor(cx: &mut App) {
        let executor = cx.background_executor().clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            loop {
                executor.timer(Duration::from_millis(100)).await;

                cx.update(|cx| {
                    let lost = cx
                        .try_global::<Playback>()
                        .is_some_and(|p| p.device_lost() && !p.get_loading());
                    if lost {
                        cx.update_global::<Playback, _>(|playback, cx| {
                            playback.recover_device(cx);
                        });
                    }
                });

                let should_advance = cx.update(|cx| {
                    cx.try_global::<Playback>()
                        .map(|p| {
                            p.output_ready()
                                && p.empty()
                                && p.get_playing()
                                && !p.get_loading()
                                && !p.is_scrubbing()
                        })
                        .unwrap_or(false)
                });

                if should_advance {
                    cx.update(|cx| {
                        cx.update_global::<Playback, _>(|playback, cx| {
                            playback.advance_auto(cx);
                        });
                    });
                }
            }
        })
        .detach();
    }

    fn log_event(&self, cx: &App, event_type: EventType, song_id: Option<Cuid>) {
        let Some(song_id) = song_id else {
            return;
        };
        let record = EventRecord {
            event_type,
            song_id,
            playlist_id: cx.global::<Queue>().current_playlist_id.clone(),
            position: (self.get_position() * 1000.0) as i64,
            unix_seconds: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64()),
            background_ui: cx.try_global::<BackgroundUiNotifier>().cloned(),
        };
        let tx = EVENT_TX.get_or_init(|| {
            let db = cx.global::<Database>().clone();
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

pub fn play_song_ids_now(song_ids: Vec<Cuid>, cx: &mut App) {
    if song_ids.is_empty() {
        return;
    }
    cx.update_global::<Queue, _>(|queue, _| {
        queue.clear();
        queue.current_playlist_id = None;
        queue.add_songs(song_ids);
    });
    cx.update_global::<Playback, _>(|playback, cx| {
        playback.play_queue(cx);
    });
    cx.set_global(QueueChanged);
}

pub fn play_song_ids_shuffled(song_ids: Vec<Cuid>, cx: &mut App) {
    if song_ids.is_empty() {
        return;
    }
    cx.update_global::<Queue, _>(|queue, _| {
        queue.clear();
        queue.add_songs(song_ids);
        queue.set_shuffle(true);
    });
    cx.update_global::<Playback, _>(|playback, cx| {
        playback.play_queue(cx);
    });
    cx.set_global(QueueChanged);
}

pub fn play_song_now(song_id: Cuid, cx: &mut App) {
    play_song_ids_now(vec![song_id], cx);
}

pub fn play_album_now(album_id: Cuid, cx: &mut App) {
    let db = cx.global::<Database>().clone();
    let bg = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let song_ids = bg
            .spawn(async move {
                db.get_album_songs(&album_id)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|song| song.id)
                    .collect::<Vec<_>>()
            })
            .await;
        if song_ids.is_empty() {
            return;
        }
        cx.update(|cx| play_song_ids_now(song_ids, cx));
    })
    .detach();
}

pub fn play_artist_now(artist_id: Cuid, cx: &mut App) {
    let db = cx.global::<Database>().clone();
    let bg = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let song_ids = bg
            .spawn(async move { db.get_artist_song_ids(&artist_id).unwrap_or_default() })
            .await;
        if song_ids.is_empty() {
            return;
        }
        cx.update(|cx| play_song_ids_now(song_ids, cx));
    })
    .detach();
}

pub fn play_album_next(album_id: Cuid, cx: &mut App) {
    let db = cx.global::<Database>().clone();
    let bg = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let song_ids = bg
            .spawn(async move {
                db.get_album_songs(&album_id)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|song| song.id)
                    .collect::<Vec<_>>()
            })
            .await;
        if song_ids.is_empty() {
            return;
        }
        cx.update(|cx| {
            cx.update_global::<Queue, _>(|queue, _| {
                queue.add_songs_next(song_ids);
            });
            cx.set_global(QueueChanged);
        });
    })
    .detach();
}

pub fn play_album_last(album_id: Cuid, cx: &mut App) {
    let db = cx.global::<Database>().clone();
    let bg = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let song_ids = bg
            .spawn(async move {
                db.get_album_songs(&album_id)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|song| song.id)
                    .collect::<Vec<_>>()
            })
            .await;
        if song_ids.is_empty() {
            return;
        }
        cx.update(|cx| {
            cx.update_global::<Queue, _>(|queue, _| {
                queue.add_songs(song_ids);
            });
            cx.set_global(QueueChanged);
        });
    })
    .detach();
}

pub fn play_playlist_now(playlist_id: Cuid, cx: &mut App) {
    let db = cx.global::<Database>().clone();
    let bg = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let pl_id = playlist_id.clone();
        let song_ids = bg
            .spawn(async move {
                db.get_playlist_songs(&playlist_id)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|pt| pt.song.id)
                    .collect::<Vec<_>>()
            })
            .await;
        if song_ids.is_empty() {
            return;
        }
        cx.update(|cx| {
            play_song_ids_now(song_ids, cx);
            cx.update_global::<Queue, _>(|queue, _| {
                queue.current_playlist_id = Some(pl_id);
            });
        });
    })
    .detach();
}

pub fn play_playlist_next(playlist_id: Cuid, cx: &mut App) {
    let db = cx.global::<Database>().clone();
    let bg = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let song_ids = bg
            .spawn(async move {
                db.get_playlist_songs(&playlist_id)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|pt| pt.song.id)
                    .collect::<Vec<_>>()
            })
            .await;
        if song_ids.is_empty() {
            return;
        }
        cx.update(|cx| {
            cx.update_global::<Queue, _>(|queue, _| {
                queue.add_songs_next(song_ids);
            });
            cx.set_global(QueueChanged);
        });
    })
    .detach();
}

pub fn play_playlist_last(playlist_id: Cuid, cx: &mut App) {
    let db = cx.global::<Database>().clone();
    let bg = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let song_ids = bg
            .spawn(async move {
                db.get_playlist_songs(&playlist_id)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|pt| pt.song.id)
                    .collect::<Vec<_>>()
            })
            .await;
        if song_ids.is_empty() {
            return;
        }
        cx.update(|cx| {
            cx.update_global::<Queue, _>(|queue, _| {
                queue.add_songs(song_ids);
            });
            cx.set_global(QueueChanged);
        });
    })
    .detach();
}
