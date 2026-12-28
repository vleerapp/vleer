use crate::ui::assets::{ImageRequest, cover_uri};
use crate::ui::components::nav::{ArtistLine, SongAlbum};
use gpui::prelude::FluentBuilder;
use gpui::*;
use spectrum_analyzer::scaling::divide_by_N;
use spectrum_analyzer::windows::hann_window;
use spectrum_analyzer::{FrequencyLimit, samples_fft_to_spectrum};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::{
    data::{
        config::Config,
        db::Database,
        images::priority,
        models::{Cuid, Origin},
        streaming::AudioInfo,
    },
    media::{
        playback::Playback,
        queue::{Queue, RepeatMode},
        visualizer::{TAP_SIZE, VisualizerState},
    },
    ui::{
        components::{
            button::Button,
            context_menu::{
                ContextMenu, CoversChanged, LibraryDataChanged, QueueChanged,
                song_context_menu_items,
            },
            div::{flex_col, flex_row},
            icons::{self, badges_width, icon, source_badges, source_icons},
            progress_bar::progress_slider,
            slider::slider,
        },
        layout::SidePanel,
        variables::Variables,
    },
};

const MIN_BARS: usize = 16;
const MAX_BARS: usize = 512;
const BAR_WIDTH: f32 = 4.0;
const BAR_GAP: f32 = 2.0;
const FREQ_LO: f32 = 30.0;
const FREQ_HI: f32 = 16_000.0;
const FLOOR_DB: f32 = -70.0;
const MAX_DB: f32 = -6.0;
const ATTACK: f32 = 40.0;
const RELEASE: f32 = 10.0;
const HOLD_GRAVITY: f32 = 0.05;
const EPSILON: f32 = 0.002;
const SILENT_AFTER: f32 = 0.15;
const WINDOW_GAIN: f32 = 4.0;
const CAP_ALPHA: f32 = 0.6;
const CAP_HEIGHT: f32 = 2.0;
const BEAT_AVG_TAU: f32 = 0.4;
const BEAT_AVG_WEIGHT: f32 = 0.9;
const BEAT_GATE: f32 = 0.08;
const BEAT_GAIN: f32 = 2.5;
const BEAT_SUSTAIN_POWER: i32 = 4;

fn with_alpha(color: gpui::Rgba, alpha: f32) -> gpui::Rgba {
    color.alpha(alpha)
}

struct Bars {
    last_written: u64,
    last_tick: Option<Instant>,
    last_fresh: Option<Instant>,
    band_key: (usize, u32, usize),
    bands: Vec<(usize, usize)>,
    samples: Vec<f32>,
    targets: Vec<f32>,
    averages: Vec<f32>,
    averages_seeded: bool,
    levels: Vec<f32>,
    holds: Vec<f32>,
    hold_vel: Vec<f32>,
    alive: bool,
}

impl Bars {
    fn new() -> Self {
        Self {
            last_written: 0,
            last_tick: None,
            last_fresh: None,
            band_key: (0, 0, 0),
            bands: Vec::new(),
            samples: Vec::with_capacity(TAP_SIZE),
            targets: Vec::new(),
            averages: Vec::new(),
            averages_seeded: false,
            levels: Vec::new(),
            holds: Vec::new(),
            hold_vel: Vec::new(),
            alive: false,
        }
    }

    fn analyze(
        &mut self,
        state: &VisualizerState,
        count: usize,
        fft: usize,
        emphasize_beats: bool,
        fresh_dt: f32,
    ) {
        let rate = state.snapshot(&mut self.samples);
        if self.samples.len() != TAP_SIZE || fft > TAP_SIZE || rate == 0 {
            return;
        }
        let windowed = hann_window(&self.samples[TAP_SIZE - fft..]);
        let Ok(spectrum) =
            samples_fft_to_spectrum(&windowed, rate, FrequencyLimit::All, Some(&divide_by_N))
        else {
            return;
        };
        let data = spectrum.data();

        if self.band_key != (count, rate, fft) {
            let bin_hz = rate as f32 / fft as f32;
            let ratio = FREQ_HI / FREQ_LO;
            self.bands = (0..count)
                .map(|i| {
                    let lo = FREQ_LO * ratio.powf(i as f32 / count as f32);
                    let hi = FREQ_LO * ratio.powf((i + 1) as f32 / count as f32);
                    let lo_bin = ((lo / bin_hz) as usize).min(data.len().saturating_sub(1));
                    let hi_bin = ((hi / bin_hz).ceil() as usize)
                        .max(lo_bin + 1)
                        .min(data.len());
                    (lo_bin, hi_bin.max(lo_bin + 1).min(data.len()))
                })
                .collect();
            self.band_key = (count, rate, fft);
        }

        let avg_alpha = 1.0 - (-fresh_dt / BEAT_AVG_TAU).exp();
        for (i, &(lo, hi)) in self.bands.iter().enumerate() {
            let peak = data[lo..hi]
                .iter()
                .map(|(_, v)| v.val() * WINDOW_GAIN)
                .fold(0.0f32, f32::max);
            let db = 20.0 * (peak + 1e-9).log10();
            let level = ((db - FLOOR_DB) / (MAX_DB - FLOOR_DB)).clamp(0.0, 1.0);
            self.targets[i] = if emphasize_beats {
                if !self.averages_seeded {
                    self.averages[i] = level;
                }
                let avg = self.averages[i];
                self.averages[i] += (level - avg) * avg_alpha;
                let beat =
                    ((level - avg * BEAT_AVG_WEIGHT - BEAT_GATE) * BEAT_GAIN).clamp(0.0, 1.0);
                beat.max(level.powi(BEAT_SUSTAIN_POWER))
            } else {
                self.averages[i] = level;
                level
            };
        }
    }

    fn step(&mut self, state: &VisualizerState, width: f32, fft: usize, emphasize_beats: bool) {
        let now = Instant::now();
        let dt = self
            .last_tick
            .map(|t| (now - t).as_secs_f32().min(0.1))
            .unwrap_or(1.0 / 60.0);
        self.last_tick = Some(now);

        let count = ((width / (BAR_WIDTH + BAR_GAP)) as usize).clamp(MIN_BARS, MAX_BARS);
        if self.levels.len() != count {
            self.targets = vec![0.0; count];
            self.averages = vec![0.0; count];
            self.averages_seeded = false;
            self.levels = vec![0.0; count];
            self.holds = vec![0.0; count];
            self.hold_vel = vec![0.0; count];
            self.band_key = (0, 0, 0);
        }

        let written = state.written();
        let fresh = written != self.last_written;
        self.last_written = written;
        let fresh_dt = self
            .last_fresh
            .map(|t| (now - t).as_secs_f32().min(0.1))
            .unwrap_or(1.0 / 60.0);
        if fresh {
            self.last_fresh = Some(now);
        }
        let stopped = self
            .last_fresh
            .is_none_or(|t| (now - t).as_secs_f32() > SILENT_AFTER);

        if fresh {
            self.analyze(state, count, fft, emphasize_beats, fresh_dt);
            self.averages_seeded = true;
        } else if stopped {
            self.targets.fill(0.0);
        }

        let mut alive = false;
        for i in 0..count {
            let target = self.targets[i];
            let rate = if target > self.levels[i] {
                ATTACK
            } else {
                RELEASE
            };
            self.levels[i] += (target - self.levels[i]) * (rate * dt).min(1.0);

            if self.levels[i] >= self.holds[i] {
                self.holds[i] = self.levels[i];
                self.hold_vel[i] = 0.0;
            } else {
                self.hold_vel[i] += HOLD_GRAVITY * dt;
                self.holds[i] = (self.holds[i] - self.hold_vel[i] * dt).max(self.levels[i]);
            }
            if self.levels[i] > EPSILON || self.holds[i] > EPSILON {
                alive = true;
            }
        }
        self.alive = alive;
    }

    fn paint(
        &self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        color: gpui::Rgba,
        cap: Option<gpui::Rgba>,
    ) {
        let count = self.levels.len();
        let w = f32::from(bounds.size.width);
        let h = f32::from(bounds.size.height);
        if count == 0 || w <= 0.0 || h <= 0.0 {
            return;
        }
        let step = w / count as f32;
        let bar_w = (step - BAR_GAP).max(1.0);
        let origin = bounds.origin;
        let rect = |x: f32, bottom: f32, rw: f32, rh: f32| {
            Bounds::new(
                point(origin.x + px(x), origin.y + px(h - bottom - rh)),
                size(px(rw), px(rh)),
            )
        };

        for i in 0..count {
            let x = i as f32 * step;
            if self.levels[i] > EPSILON {
                window.paint_quad(fill(rect(x, 0.0, bar_w, self.levels[i] * h), color));
            }
            if let Some(cap) = cap
                && self.holds[i] > EPSILON
            {
                window.paint_quad(fill(
                    rect(
                        x,
                        (self.holds[i] * h).min(h - CAP_HEIGHT),
                        bar_w,
                        CAP_HEIGHT,
                    ),
                    cap,
                ));
            }
        }
    }
}

const QUALITY_CHAR: f32 = 8.4;
const VOLUME_SECTION: f32 = 270.0;
const CENTER_SECTION: f32 = 288.0;

fn describe(info: &AudioInfo) -> Vec<String> {
    let format = info
        .format
        .as_deref()
        .filter(|format| !matches!(*format, "" | "unknown"))
        .map(str::to_uppercase);
    let transcoded = info.transcoded.then(|| "transcoded".to_string());
    [format, info.quality(), transcoded]
        .into_iter()
        .flatten()
        .collect()
}

#[allow(dead_code)]
struct CachedSong {
    id: Cuid,
    title: String,
    artist: String,
    cover: Option<String>,
    album_id: Option<Cuid>,
}

pub struct Player {
    cached_song_data: Option<CachedSong>,
    context_menu: Entity<ContextMenu>,
    bars: Rc<RefCell<Bars>>,
}

impl Player {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Playback>(|_this, cx| {
            cx.notify();
        })
        .detach();

        cx.observe_global::<Queue>(|_this, cx| {
            cx.notify();
        })
        .detach();

        cx.observe_global::<LibraryDataChanged>(|_this, cx| {
            cx.global::<Queue>().reset_current_song_cache();
            cx.notify();
        })
        .detach();

        cx.observe_global::<CoversChanged>(|_this, cx| {
            cx.global::<Queue>().invalidate_current_song_cache();
            cx.notify();
        })
        .detach();

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;

                let should_refresh = cx.update(|cx| {
                    cx.try_global::<Playback>()
                        .map(|playback| playback.get_playing() || playback.get_loading())
                        .unwrap_or(false)
                });

                if !should_refresh {
                    continue;
                }

                cx.update(|cx| {
                    let _ = this.update(cx, |_this, cx| {
                        cx.notify();
                    });
                });
            }
        })
        .detach();

        Self {
            cached_song_data: None,
            context_menu: cx.new(|_| ContextMenu::new()),
            bars: Rc::new(RefCell::new(Bars::new())),
        }
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let variables = cx.global::<Variables>();

        let current_song = if let Some(song) = cx.global::<Queue>().get_current_song() {
            let title = song.title.clone();

            let cover = Some(cover_uri(
                song.image_id.as_deref(),
                ImageRequest::Track(song.id.clone()),
            ));

            let artists_vec = if song.artists.is_empty() {
                vec!["Unknown Artist".to_string()]
            } else {
                song.artists.clone()
            };

            let separator = " · ";
            let mut artist = String::new();
            let mut artist_ranges: Vec<Range<usize>> = Vec::new();
            for (i, name) in artists_vec.iter().enumerate() {
                if i > 0 {
                    artist.push_str(separator);
                }
                let start = artist.len();
                artist.push_str(name);
                let end = artist.len();
                artist_ranges.push(start..end);
            }

            self.cached_song_data = Some(CachedSong {
                id: song.id.clone(),
                title: title.clone(),
                artist: artist.clone(),
                cover: cover.clone(),
                album_id: song.album_id.clone(),
            });
            let album = SongAlbum::of(cx.global::<Database>(), &song.id, song.album_id.as_ref());
            Some((title, artist, cover, album, artist_ranges))
        } else {
            self.cached_song_data = None;
            None::<(
                String,
                String,
                Option<String>,
                Option<SongAlbum>,
                Vec<Range<usize>>,
            )>
        };

        priority::set_playing(self.cached_song_data.as_ref().map(|c| c.id.clone()));

        let is_playing = cx.global::<Playback>().get_playing();
        let volume = cx.global::<Playback>().get_volume();
        let repeat_mode = cx.global::<Queue>().get_repeat_mode();
        let is_shuffle = cx.global::<Queue>().get_shuffle();
        let side_panel = cx.try_global::<SidePanel>().copied().unwrap_or_default();
        let queue_visible = side_panel == SidePanel::Queue;
        let lyrics_visible = side_panel == SidePanel::Lyrics;

        let spectrum = cx.global::<Config>().get().appearance.spectrum.clone();
        let visualizer_enabled = spectrum.enabled;
        if visualizer_enabled && (is_playing || self.bars.borrow().alive) {
            window.request_animation_frame();
        }
        let spectrum_layer = visualizer_enabled.then(|| {
            let bars = self.bars.clone();
            let state = cx.global::<Playback>().visualizer_state();
            let color = variables.text_muted;
            let cap = spectrum
                .peak_caps
                .then(|| with_alpha(variables.text_muted, CAP_ALPHA));
            let fft = spectrum.fft_size.samples();
            let emphasize_beats = spectrum.emphasize_beats;
            div().absolute().inset_0().child(
                canvas(
                    move |_, _, _| {},
                    move |bounds, _, window, _| {
                        let mut bars = bars.borrow_mut();
                        bars.step(&state, f32::from(bounds.size.width), fft, emphasize_beats);
                        bars.paint(bounds, window, color, cap);
                    },
                )
                .size_full(),
            )
        });

        let play_button = Button::new("play_pause")
            .icon(if is_playing {
                icons::PAUSE
            } else {
                icons::PLAY
            })
            .on_click(cx.listener(|_this, _event, _window, cx| {
                cx.update_global::<Playback, _>(|playback, _cx| {
                    playback.play_pause();
                });
                cx.notify();
            }));

        let prev_button = Button::new("previous")
            .icon(icons::PREVIOUS)
            .on_click(cx.listener(|_this, _event, _window, cx| {
                cx.update_global::<Playback, _>(|playback, _cx| {
                    playback.previous();
                });
                cx.notify();
            }));

        let next_button = Button::new("next").icon(icons::NEXT).on_click(cx.listener(
            |_this, _event, _window, cx| {
                cx.update_global::<Playback, _>(|playback, _cx| {
                    playback.next();
                });
                cx.notify();
            },
        ));

        let shuffle_button = Button::new("shuffle")
            .icon(icons::SHUFFLE)
            .color(if is_shuffle {
                variables.accent
            } else {
                variables.text_secondary
            })
            .hover_color(if is_shuffle {
                variables.accent
            } else {
                variables.text
            })
            .on_click(cx.listener(|_this, _event, _window, cx| {
                cx.update_global::<Queue, _>(|queue, _cx| {
                    queue.set_shuffle(queue.get_shuffle() ^ true);
                });
                cx.set_global(QueueChanged);
            }));

        let repeat_icon = match repeat_mode {
            RepeatMode::Off => icons::REPLAY,
            RepeatMode::All => icons::REPLAY,
            RepeatMode::One => icons::REPLAY_1,
        };
        let is_repeat_active = repeat_mode != RepeatMode::Off;

        let repeat_button = Button::new("repeat")
            .icon(repeat_icon)
            .color(if is_repeat_active {
                variables.accent
            } else {
                variables.text_secondary
            })
            .hover_color(if is_repeat_active {
                variables.accent
            } else {
                variables.text
            })
            .on_click(cx.listener(|_this, _event, _window, cx| {
                cx.update_global::<Queue, _>(|queue, _cx| {
                    queue.cycle_repeat_mode();
                });
                cx.notify();
            }));

        let controls = flex_row()
            .gap(px(variables.padding_8))
            .items_center()
            .justify_center()
            .child(shuffle_button)
            .child(prev_button)
            .child(play_button)
            .child(next_button)
            .child(repeat_button);

        let track_info =
            if let Some((title, artist, cover_uri, album, artist_ranges)) = current_song {
                let ctx_menu = self.context_menu.clone();
                let song_id = cx.global::<Queue>().get_current_song_id();

                flex_row()
                    .gap(px(variables.padding_8))
                    .items_center()
                    .on_mouse_down(MouseButton::Right, move |event, _window, cx| {
                        if let Some(id) = &song_id {
                            let items = song_context_menu_items(id.clone(), cx);
                            ctx_menu.update(cx, |menu, cx| {
                                menu.show(event.position, items, cx);
                            });
                        }
                    })
                    .child(
                        div()
                            .size(px(36.0))
                            .flex_shrink_0()
                            .bg(variables.border)
                            .children(cover_uri.map(|uri| {
                                img(format!("{}?size=50", uri))
                                    .size(px(36.0))
                                    .object_fit(ObjectFit::Cover)
                            })),
                    )
                    .child(
                        flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .id("player-title")
                                    .self_start()
                                    .max_w_full()
                                    .font_weight(FontWeight(500.0))
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .when_some(album, |title, album| {
                                        title.cursor_pointer().hover(|s| s.underline()).on_click(
                                            move |_event, window, cx| {
                                                album.clone().open(window, cx);
                                            },
                                        )
                                    })
                                    .child(title),
                            )
                            .child(
                                flex_row()
                                    .id("player-artist-line")
                                    .w_full()
                                    .items_center()
                                    .gap(px(variables.padding_8))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_color(variables.text_secondary)
                                            .child(ArtistLine::new(
                                                "player-artist-line-text",
                                                artist,
                                                artist_ranges,
                                            )),
                                    ),
                            ),
                    )
                    .into_any_element()
            } else {
                flex_row()
                    .gap(px(variables.padding_8))
                    .items_center()
                    .child(div().size(px(36.0)).bg(variables.border).into_any_element())
                    .child(
                        flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(FontWeight(500.0))
                                    .text_color(variables.text_secondary)
                                    .child("No Song Playing"),
                            )
                            .child(div().text_color(variables.text_muted).child("")),
                    )
                    .into_any_element()
            };

        let volume_icon = match volume {
            0.0 => icons::VOLUME_MUTE,
            v if v <= 0.25 => icons::VOLUME_1,
            v if v <= 0.50 => icons::VOLUME_2,
            v if v <= 0.75 => icons::VOLUME_3,
            v if v <= 1.0 => icons::VOLUME_4,
            _ => icons::VOLUME_1,
        };

        let queue_button = Button::new("queue-toggle")
            .icon(icons::QUEUE)
            .color(if queue_visible {
                variables.accent
            } else {
                variables.text_secondary
            })
            .hover_color(if queue_visible {
                variables.accent
            } else {
                variables.text
            })
            .on_click(cx.listener(|_this, _event, _window, cx| {
                cx.update_global::<SidePanel, _>(|panel, _cx| {
                    panel.toggle(SidePanel::Queue);
                });
                cx.notify();
            }));

        let lyrics_button = Button::new("lyrics-toggle")
            .icon(icons::LYRICS)
            .color(if lyrics_visible {
                variables.accent
            } else {
                variables.text_secondary
            })
            .hover_color(if lyrics_visible {
                variables.accent
            } else {
                variables.text
            })
            .on_click(cx.listener(|_this, _event, _window, cx| {
                cx.update_global::<SidePanel, _>(|panel, _cx| {
                    panel.toggle(SidePanel::Lyrics);
                });
                cx.notify();
            }));

        let details = cx
            .global::<Playback>()
            .get_audio_info()
            .map(|info| describe(&info))
            .unwrap_or_default();
        let origin = self
            .cached_song_data
            .as_ref()
            .map(|song| cx.global::<Database>().song_origin(&song.id))
            .filter(Origin::visible);
        let badges = origin.as_ref().map(Origin::badges).unwrap_or_default();
        let room =
            (f32::from(window.viewport_size().width) - CENTER_SECTION) / 2.0 - VOLUME_SECTION;
        let text_width =
            |text: &str| text.chars().count() as f32 * QUALITY_CHAR + variables.padding_8;
        let full = details.join(" · ");
        let named = badges_width(badges.iter().map(|badge| badge.name.as_str()));
        let icons_only = named + text_width(&full) > room;
        let left = room
            - if icons_only {
                badges_width(badges.iter().map(|_| ""))
            } else {
                named
            };
        let quality = std::iter::once(full)
            .chain(details.into_iter().take(2).rev())
            .find(|text| !text.is_empty() && text_width(text) <= left);
        let sources = origin.map(|origin| {
            if icons_only {
                source_icons("player-source", &origin, variables).px(px(8.0))
            } else {
                source_badges("player-source", &origin, variables).px(px(8.0))
            }
        });

        let volume_display = flex_row()
            .gap(px(variables.padding_8))
            .items_center()
            .justify_end()
            .children(quality.map(|details| {
                div()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .text_color(variables.text_secondary)
                    .child(details)
                    .px(px(8.0))
            }))
            .children(sources)
            .child(lyrics_button)
            .child(queue_button)
            .child(div().pl(px(8.0)).child(icon(volume_icon)))
            .child(
                slider()
                    .id("volume-slider")
                    .w(px(150.0))
                    .h(px(16.0))
                    .value(volume)
                    .on_change(|value, _window, cx| {
                        cx.update_global::<Playback, _>(|playback, _cx| {
                            playback.set_volume(value);
                        });

                        cx.update_global::<Config, _>(|config, _cx| {
                            config.set(|s| s.playback.volume = value);
                        });
                    }),
            );

        flex_col()
            .h_full()
            .relative()
            .children(spectrum_layer)
            .p(px(variables.padding_16))
            .gap(px(variables.padding_16))
            .child(
                flex_row()
                    .h(px(36.0))
                    .w_full()
                    .items_center()
                    .gap(px(variables.padding_16))
                    .child(div().flex_1().min_w_0().child(track_info))
                    .child(div().flex_shrink_0().child(controls))
                    .child(div().flex_1().min_w_0().child(volume_display)),
            )
            .child(
                progress_slider()
                    .id("playback-progress")
                    .w_full()
                    .h(px(16.0))
                    .current_time(cx.global::<Playback>().get_position())
                    .duration(
                        cx.global::<Queue>()
                            .get_current_song()
                            .map(|s| s.duration as f32 / 1000.0)
                            .unwrap_or(0.0),
                    )
                    .on_scrub(|value, window, cx| {
                        let duration = cx
                            .global::<Queue>()
                            .get_current_song()
                            .map(|s| s.duration as f32 / 1000.0)
                            .unwrap_or(0.0);

                        if duration > 0.0 {
                            cx.update_global::<Playback, _>(|playback, _cx| {
                                playback.scrub((value * duration).min((duration - 1.0).max(0.0)));
                            });
                            window.refresh();
                        }
                    })
                    .on_seek(|value, window, cx| {
                        let duration = cx
                            .global::<Queue>()
                            .get_current_song()
                            .map(|s| s.duration as f32 / 1000.0)
                            .unwrap_or(0.0);

                        if duration > 0.0 {
                            let seek_time = value * duration;

                            cx.update_global::<Playback, _>(|playback, _cx| {
                                if let Err(e) = playback.finish_scrub(seek_time) {
                                    tracing::error!("Failed to seek: {}", e);
                                }
                            });

                            window.refresh();
                        }
                    }),
            )
            .child(div().absolute().size_0().child(self.context_menu.clone()))
    }
}
