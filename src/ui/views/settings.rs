use gpui::{Context, Entity, IntoElement, Render, prelude::FluentBuilder as _, *};

use crate::data::config::{Config, FftSize, ListenbrainzSettings, QualitySetting, UpdateChannel};
use crate::data::db::Database;
use crate::data::downloads::DownloadManager;
use crate::data::models::{Cuid, Server};
use crate::data::scanner::{Scanner, expand_tilde, missing_count_in};
use crate::data::sync::{ConnectStatus, Login, ServerStatus, SyncManager};
use crate::media::playback::Playback;
use crate::services::lastfm::{LastfmAuthStatus, LastfmClient};
use crate::services::listenbrainz::{ListenbrainzClient, ListenbrainzStatus};
use crate::ui::components::button::{Button, ButtonVariant};
use crate::ui::components::context_menu::{LibraryDataChanged, QueueChanged, ServersChanged};
use crate::ui::components::div::{MiddleTruncate, flex_col, flex_row};
use crate::ui::components::icons::{self, LINK, icon};
use crate::ui::components::input::{InputEvent, TextInput};
use crate::ui::components::nav::open_missing_songs;
use crate::ui::components::scrollbar::ScrollableElement;
use crate::ui::components::slider::slider;
use crate::ui::components::switch::Switch;
use crate::ui::variables::Variables;
use crate::updater::{UpdateStatus, Updater, is_managed_externally, run_check_in_background};
use tracing::error;

const CONTENT_WIDTH: f32 = 704.0;
const APP_ICON: &str = "!bundled:images/icon-512.png";
const TELEMETRY_DASHBOARD: &str = "https://vleer.app/stats";

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Appearance,
    Playback,
    Servers,
    Privacy,
    Integrations,
    About,
}

impl SettingsTab {
    const ALL: [Self; 7] = [
        Self::General,
        Self::Appearance,
        Self::Playback,
        Self::Servers,
        Self::Privacy,
        Self::Integrations,
        Self::About,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Appearance => "appearance",
            Self::Playback => "playback",
            Self::Servers => "servers",
            Self::Privacy => "privacy",
            Self::Integrations => "integrations",
            Self::About => "about",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Playback => "Playback",
            Self::Servers => "OpenSubsonic",
            Self::Privacy => "Privacy",
            Self::Integrations => "Integrations",
            Self::About => "About",
        }
    }
}

fn setting(
    variables: &Variables,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    control: impl IntoElement,
) -> Div {
    flex_row()
        .justify_between()
        .gap(px(variables.padding_16))
        .w_full()
        .child(
            flex_col()
                .flex_1()
                .min_w_0()
                .items_start()
                .gap(px(variables.padding_8))
                .child(div().text_color(variables.text).child(title.into()))
                .child(
                    div()
                        .text_sm()
                        .line_height(px(18.0))
                        .text_color(variables.text_secondary)
                        .child(description.into()),
                ),
        )
        .child(div().flex_shrink_0().child(control))
}

#[derive(IntoElement)]
struct Group {
    variables: Variables,
    title: &'static str,
    rows: Div,
    count: usize,
}

fn group(variables: &Variables, title: &'static str) -> Group {
    Group {
        variables: *variables,
        title,
        rows: flex_col().gap(px(variables.padding_16)).w_full(),
        count: 0,
    }
}

impl ParentElement for Group {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        for element in elements {
            if self.count > 0 {
                self.rows.extend([div()
                    .h(px(1.0))
                    .w_full()
                    .bg(self.variables.element_hover)
                    .into_any_element()]);
            }
            self.rows.extend([element]);
            self.count += 1;
        }
    }
}

impl RenderOnce for Group {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        flex_col()
            .gap(px(self.variables.padding_16))
            .w_full()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_sm()
                    .text_color(self.variables.text_secondary)
                    .child(self.title),
            )
            .child(self.rows)
    }
}

fn related(variables: &Variables) -> Div {
    flex_col().gap(px(variables.padding_16)).w_full()
}

fn page(variables: &Variables) -> Div {
    flex_col()
        .gap(px(variables.padding_32))
        .w_full()
        .max_w(px(CONTENT_WIDTH))
}

fn add_scan_path(window: &mut Window, cx: &mut App) {
    let options = PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: None,
    };
    let receiver = cx.prompt_for_paths(options);
    let window_handle = window.window_handle();
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(paths))) = receiver.await
            && let Some(path) = paths.into_iter().next()
            && let Some(path_str) = path.to_str()
        {
            let path_str = path_str.to_string();
            cx.update_global::<Config, _>(|config: &mut Config, _cx| {
                config.set(|s| {
                    if !s.library.paths.contains(&path_str) {
                        s.library.paths.push(path_str);
                    }
                });
            });
            let _ = window_handle.update(cx, |_, window, _cx| {
                window.refresh();
            });
        }
    })
    .detach();
}

fn relocate_scan_path(old: String, window: &mut Window, cx: &mut App) {
    let options = PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: None,
    };
    let receiver = cx.prompt_for_paths(options);
    let window_handle = window.window_handle();
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(paths))) = receiver.await else {
            return;
        };
        let Some(new) = paths
            .into_iter()
            .next()
            .and_then(|p| p.to_str().map(str::to_string))
        else {
            return;
        };
        let (db, scanner, taken) = cx.update(|cx| {
            let taken = cx
                .global::<Config>()
                .get()
                .library
                .paths
                .iter()
                .any(|p| expand_tilde(p) == std::path::Path::new(&new));
            (
                cx.global::<Database>().clone(),
                cx.global::<Scanner>().clone(),
                taken,
            )
        });
        if taken || expand_tilde(&old) == std::path::Path::new(&new) {
            return;
        }
        let old_dir = expand_tilde(&old).to_string_lossy().into_owned();
        let new_dir = new.clone();
        let moved = cx
            .background_executor()
            .spawn(async move {
                scanner
                    .relocate_path_exclusive(&db, &old_dir, &new_dir)
                    .await
            })
            .await;
        if let Err(e) = moved {
            error!("failed to relocate scan path: {e}");
            return;
        }
        cx.update(|cx| {
            cx.update_global::<Config, _>(|config, _cx| {
                config.set(|s| {
                    if let Some(slot) = s.library.paths.iter_mut().find(|p| **p == old) {
                        *slot = new;
                    }
                });
            });
            cx.set_global(LibraryDataChanged);
            cx.set_global(QueueChanged);
        });
        let _ = window_handle.update(cx, |_, window, _cx| {
            window.refresh();
        });
    })
    .detach();
}

fn remove_scan_path(path: String, cx: &mut App) {
    cx.update_global::<Config, _>(|config, _cx| {
        config.set(|s| {
            s.library.paths.retain(|p| p != &path);
        });
    });

    let db = cx.global::<Database>().clone();
    let scanner = cx.global::<Scanner>().clone();
    let dir = expand_tilde(&path).to_string_lossy().into_owned();
    cx.spawn(async move |cx| {
        let bg = cx.background_executor().clone();
        let deleted = bg
            .spawn(async move { scanner.delete_path_exclusive(&db, &dir).await })
            .await;
        match deleted {
            Ok(n) if n > 0 => {
                cx.update(|cx| {
                    cx.set_global(LibraryDataChanged);
                    cx.set_global(QueueChanged);
                });
            }
            Ok(_) => {}
            Err(e) => {
                error!("failed to delete songs under removed scan path: {e}");
            }
        }
    })
    .detach();
}

#[derive(IntoElement)]
struct ScanPathsList;

impl RenderOnce for ScanPathsList {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let variables = *cx.global::<Variables>();
        let paths = cx.global::<Config>().get().library.paths.clone();

        flex_col().gap(px(variables.padding_8)).w_full().children(
            paths.into_iter().enumerate().map(move |(i, path)| {
                let missing = missing_count_in(&path);
                flex_row()
                    .justify_between()
                    .items_center()
                    .gap(px(variables.padding_16))
                    .w_full()
                    .p(px(variables.padding_16))
                    .bg(variables.element)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(MiddleTruncate::new(path.clone(), variables.text)),
                    )
                    .child(
                        flex_row()
                            .items_center()
                            .gap(px(variables.padding_16))
                            .flex_shrink_0()
                            .when(missing > 0, |this| {
                                let path = path.clone();
                                this.child(
                                    Button::new(format!("missing-path-{i}"))
                                        .icon(icons::WARNING)
                                        .color(variables.warning)
                                        .hover_color(variables.warning)
                                        .m(px(-8.0))
                                        .on_click(move |_event, window, cx| {
                                            open_missing_songs(path.clone(), window, cx);
                                        }),
                                )
                            })
                            .child({
                                let path = path.clone();
                                div()
                                    .id(SharedString::from(format!("relocate-path-{i}")))
                                    .cursor_pointer()
                                    .text_color(variables.text_secondary)
                                    .hover_style(|s| s.text_color(variables.text))
                                    .child("Replace")
                                    .on_click(move |_event, window, cx| {
                                        relocate_scan_path(path.clone(), window, cx);
                                    })
                            })
                            .child(
                                Button::new(format!("remove-path-{i}"))
                                    .icon(icons::X)
                                    .m(px(-8.0))
                                    .on_click(move |_event, _window, cx| {
                                        remove_scan_path(path.clone(), cx);
                                    }),
                            ),
                    )
            }),
        )
    }
}

#[derive(IntoElement)]
struct EqSection {
    gain_inputs: Vec<Entity<TextInput>>,
    freq_inputs: Vec<Entity<TextInput>>,
    q_inputs: Vec<Entity<TextInput>>,
}

impl RenderOnce for EqSection {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let variables = cx.global::<Variables>();
        let eq = cx.global::<Config>().get().playback.equalizer.clone();

        let label_w = px(52.0);
        let cell_w = px(60.0);
        let cell_h = px(24.0);
        let slider_h = px(150.0);
        let gap_small = px(2.0);
        let gap_large = px(8.0);

        let label_cell = |text: &'static str| {
            div()
                .w(label_w)
                .h(cell_h)
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_end()
                .pr(px(14.0))
                .text_color(variables.text_secondary)
                .child(text)
        };

        let gain_inputs = self.gain_inputs.clone();

        div()
            .bg(variables.element)
            .p(px(variables.padding_16))
            .flex_shrink_0()
            .self_start()
            .child(
                flex_col()
                    .gap(gap_small)
                    .child(
                        flex_col()
                            .gap(gap_large)
                            .child(
                                flex_row()
                                    .items_start()
                                    .gap(gap_small)
                                    .child(label_cell("Gain"))
                                    .children(self.gain_inputs.into_iter().map(|entity| {
                                        div()
                                            .w(cell_w)
                                            .h(cell_h)
                                            .flex_shrink_0()
                                            .overflow_hidden()
                                            .child(entity)
                                    })),
                            )
                            .child(
                                flex_row()
                                    .items_start()
                                    .gap(gap_small)
                                    .child(div().w(label_w).h(slider_h).flex_shrink_0())
                                    .children((0..10usize).map(|i| {
                                        let gain_db = eq.gains.get(i).copied().unwrap_or(0.0);
                                        let slider_val = (gain_db + 12.0) / 24.0;
                                        let gain_inputs = gain_inputs.clone();
                                        slider()
                                            .id(SharedString::from(format!("eq-slider-{i}")))
                                            .w(cell_w)
                                            .h(slider_h)
                                            .vertical()
                                            .render_full(true)
                                            .value(slider_val.clamp(0.0, 1.0))
                                            .on_change(move |val, _win, cx| {
                                                let new_gain = val * 24.0 - 12.0;
                                                let (enabled, gains, q_values) = cx
                                                    .update_global::<Config, _>(|config, _cx| {
                                                        config.set(|s| {
                                                            if let Some(g) = s
                                                                .playback
                                                                .equalizer
                                                                .gains
                                                                .get_mut(i)
                                                            {
                                                                *g = new_gain;
                                                            }
                                                        });
                                                        let eq = &config.get().playback.equalizer;
                                                        (
                                                            eq.enabled,
                                                            eq.gains.clone(),
                                                            eq.q_values.clone(),
                                                        )
                                                    });
                                                if enabled {
                                                    cx.update_global::<Playback, _>(
                                                        |playback, _cx| {
                                                            playback.apply_eq_settings(
                                                                &gains, &q_values,
                                                            );
                                                        },
                                                    );
                                                }
                                                if let Some(input) = gain_inputs.get(i) {
                                                    input.update(cx, |inp, cx| {
                                                        inp.set_text(
                                                            format!("{:.1}", new_gain),
                                                            cx,
                                                        );
                                                    });
                                                }
                                            })
                                    })),
                            )
                            .child(
                                flex_row()
                                    .items_start()
                                    .gap(gap_small)
                                    .child(label_cell("Freq"))
                                    .children(self.freq_inputs.into_iter().map(|entity| {
                                        div()
                                            .w(cell_w)
                                            .h(cell_h)
                                            .flex_shrink_0()
                                            .overflow_hidden()
                                            .child(entity)
                                    })),
                            ),
                    )
                    .child(
                        flex_row()
                            .items_start()
                            .gap(gap_small)
                            .child(label_cell("Q"))
                            .children(self.q_inputs.into_iter().map(|entity| {
                                div()
                                    .w(cell_w)
                                    .h(cell_h)
                                    .flex_shrink_0()
                                    .overflow_hidden()
                                    .child(entity)
                            })),
                    ),
            )
    }
}

fn start_lastfm_connect(cx: &mut App) {
    let client = cx.global::<LastfmClient>().clone();
    cx.set_global(LastfmAuthStatus::Connecting);

    cx.spawn(async move |cx| {
        let bg = cx.background_executor().clone();

        let token = {
            let client = client.clone();
            bg.spawn(async move { client.request_token() }).await
        };

        let token = match token {
            Ok(t) => t,
            Err(e) => {
                cx.update(|app| app.set_global(LastfmAuthStatus::Error(e.to_string())));
                return;
            }
        };

        cx.update(|app| {
            app.open_url(&LastfmClient::auth_url(&token));
            app.set_global(LastfmAuthStatus::WaitingForBrowser);
        });

        for _ in 0..40 {
            bg.timer(std::time::Duration::from_secs(3)).await;

            let result = {
                let client = client.clone();
                let token = token.clone();
                bg.spawn(async move { client.get_session(&token) }).await
            };

            if let Ok((session_key, username)) = result {
                cx.update(|app| {
                    app.update_global::<Config, _>(|config, _cx| {
                        config.set(|s| {
                            s.integrations.lastfm.session_key = Some(session_key);
                            s.integrations.lastfm.username = Some(username);
                        });
                    });
                    app.set_global(LastfmAuthStatus::Idle);
                });
                return;
            }
        }

        cx.update(|app| {
            app.set_global(LastfmAuthStatus::Error(
                "Authorization timed out".to_string(),
            ));
        });
    })
    .detach();
}

fn start_listenbrainz_connect(cx: &mut App, token: String) {
    let client = cx.global::<ListenbrainzClient>().clone();
    let url = cx
        .global::<Config>()
        .get()
        .integrations
        .listenbrainz
        .url
        .clone();
    cx.set_global(ListenbrainzStatus::Checking);

    cx.spawn(async move |cx| {
        let result = {
            let token = token.clone();
            cx.background_executor()
                .spawn(async move { client.validate_token(&url, &token) })
                .await
        };

        cx.update(|app| match result {
            Ok(username) => {
                app.update_global::<Config, _>(|config, _cx| {
                    config.set(|s| {
                        s.integrations.listenbrainz.token = Some(token);
                        s.integrations.listenbrainz.username = Some(username);
                    });
                });
                app.set_global(ListenbrainzStatus::Idle);
            }
            Err(e) => app.set_global(ListenbrainzStatus::Error(e.to_string())),
        });
    })
    .detach();
}

struct ServerForm {
    name: Entity<TextInput>,
    url: Entity<TextInput>,
    username: Entity<TextInput>,
    password: Entity<TextInput>,
    api_key: Entity<TextInput>,
    allow_plain_password: bool,
}

struct OpenServer {
    target: Option<Cuid>,
    form: ServerForm,
}

impl ServerForm {
    fn new(server: Option<&Server>, cx: &mut Context<SettingsView>) -> Self {
        let url = server.map(|server| server.url.clone()).unwrap_or_default();
        let username = server
            .and_then(|server| server.username.clone())
            .unwrap_or_default();
        let uses_api_key = server.is_some_and(|server| server.auth == "apikey");
        let saved = "Leave empty to keep";
        let password = if server.is_some() && !uses_api_key {
            saved
        } else {
            "Password"
        };
        let api_key = if uses_api_key { saved } else { "API key" };
        let name = server.map(|server| server.name.clone()).unwrap_or_default();
        Self {
            name: cx.new(|cx| TextInput::new(cx, "Defaults to the address").with_text(name)),
            url: cx.new(|cx| TextInput::new(cx, "https://music.example.com").with_text(url)),
            username: cx.new(|cx| TextInput::new(cx, "Username").with_text(username)),
            password: cx.new(|cx| TextInput::new(cx, password).masked()),
            api_key: cx.new(|cx| TextInput::new(cx, api_key).masked()),
            allow_plain_password: server.is_some_and(|server| server.auth == "password"),
        }
    }

    fn login(&self, cx: &App) -> Login {
        Login {
            name: self.name.read(cx).text().trim().to_string(),
            url: self.url.read(cx).text().trim().to_string(),
            username: self.username.read(cx).text().trim().to_string(),
            password: self.password.read(cx).text().to_string(),
            api_key: self.api_key.read(cx).text().trim().to_string(),
            allow_plain_password: self.allow_plain_password,
        }
    }
}

fn download_usage() -> (usize, u64) {
    let mut count = 0;
    let mut bytes = 0;
    for entry in std::fs::read_dir(crate::data::downloads::downloads_dir())
        .into_iter()
        .flatten()
        .flatten()
    {
        if entry.path().extension().is_some_and(|ext| ext == "part") {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            count += 1;
            bytes += meta.len();
        }
    }
    (count, bytes)
}

type QualityChange = Box<dyn FnOnce(&mut QualitySetting)>;

fn quality_picker(
    variables: &Variables,
    id: &'static str,
    title: &'static str,
    description: &'static str,
    current: QualitySetting,
    apply: fn(&mut App, QualityChange),
) -> Div {
    let formats =
        flex_row()
            .gap(px(variables.padding_8))
            .children(QualitySetting::FORMATS.into_iter().map(|format| {
                let label = if format == "original" {
                    "Original".to_string()
                } else {
                    format.to_uppercase()
                };
                let selected = if format == "original" {
                    current.is_original()
                } else {
                    current.format == format
                };
                Button::new(format!("{id}-format-{format}"))
                    .variant(if selected {
                        ButtonVariant::Active
                    } else {
                        ButtonVariant::Default
                    })
                    .child(label)
                    .on_click(move |_event, _window, cx| {
                        apply(
                            cx,
                            Box::new(move |quality| quality.format = format.to_string()),
                        )
                    })
            }));
    let bitrates = (!current.is_original()).then(|| {
        flex_row()
            .gap(px(variables.padding_8))
            .children(QualitySetting::BITRATES.into_iter().map(|bitrate| {
                Button::new(format!("{id}-bitrate-{bitrate}"))
                    .variant(if current.bitrate == bitrate {
                        ButtonVariant::Active
                    } else {
                        ButtonVariant::Default
                    })
                    .child(format!("{bitrate}"))
                    .on_click(move |_event, _window, cx| {
                        apply(cx, Box::new(move |quality| quality.bitrate = bitrate))
                    })
            }))
    });
    setting(
        variables,
        title,
        description,
        flex_col()
            .items_end()
            .gap(px(variables.padding_8))
            .child(formats)
            .children(bitrates),
    )
}

fn input_box(variables: &Variables, input: Entity<TextInput>) -> Div {
    div()
        .w(px(260.0))
        .h(px(variables.padding_32))
        .flex_shrink_0()
        .overflow_hidden()
        .child(input)
}

fn server_detail(server: &Server, status: Option<ServerStatus>) -> String {
    let songs = format!(
        "{} song{}",
        server.song_count,
        if server.song_count == 1 { "" } else { "s" }
    );
    match status {
        Some(ServerStatus::Syncing(progress)) => match (progress.songs, progress.total) {
            (songs, Some(total)) if progress.stage.starts_with("Downloading") && songs > 0 => {
                format!("Syncing: {songs} of {total} songs")
            }
            _ => format!("Syncing: {}", progress.stage.to_lowercase()),
        },
        Some(ServerStatus::Failed(e)) => format!("Error: {e}"),
        None if server.last_synced.is_none() => format!("{} · Not synced yet", server.url),
        None => format!("{} · {songs}", server.url),
    }
}

pub struct SettingsView {
    tab: SettingsTab,
    servers: Vec<Server>,
    open_server: Option<OpenServer>,
    pending_removal: Option<(Cuid, (i64, i64))>,
    awaiting_connect: bool,
    servers_request: u64,
    gain_inputs: Vec<Entity<TextInput>>,
    freq_inputs: Vec<Entity<TextInput>>,
    q_inputs: Vec<Entity<TextInput>>,
    lastfm_threshold_input: Entity<TextInput>,
    listenbrainz_url_input: Entity<TextInput>,
    listenbrainz_token_input: Entity<TextInput>,
}

impl SettingsView {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<LibraryDataChanged>(|this, cx| {
            this.reload_servers(cx);
            cx.notify();
        })
        .detach();
        cx.observe_global::<ServersChanged>(|this, cx| {
            let (target, status) = cx.global::<SyncManager>().connect_status();
            match status {
                ConnectStatus::Connected { .. } if this.awaiting_connect => {
                    this.awaiting_connect = false;
                    if this
                        .open_server
                        .as_ref()
                        .is_some_and(|open| open.target == target)
                    {
                        this.open_server = None;
                    }
                }
                ConnectStatus::Failed(_) => this.awaiting_connect = false,
                _ => {}
            }
            this.reload_servers(cx);
            cx.notify();
        })
        .detach();
        cx.observe_global::<Config>(|this, cx| {
            let eq = cx.global::<Config>().get().playback.equalizer.clone();
            for (i, input) in this.gain_inputs.iter().enumerate() {
                let gain = eq.gains.get(i).copied().unwrap_or(0.0);
                input.update(cx, |inp, cx| {
                    inp.set_text(format!("{:.1}", gain), cx);
                });
            }
            for (i, input) in this.freq_inputs.iter().enumerate() {
                let freq = eq.frequencies.get(i).copied().unwrap_or(0);
                input.update(cx, |inp, cx| {
                    inp.set_text(format!("{}", freq), cx);
                });
            }
            for (i, input) in this.q_inputs.iter().enumerate() {
                let q = eq
                    .q_values
                    .get(i)
                    .copied()
                    .unwrap_or(crate::media::equalizer::Q_DEFAULT);
                input.update(cx, |inp, cx| {
                    inp.set_text(format!("{:.2}", q), cx);
                });
            }
            let threshold = cx
                .global::<Config>()
                .get()
                .integrations
                .lastfm
                .scrobble_threshold;
            this.lastfm_threshold_input.update(cx, |inp, cx| {
                inp.set_text(format!("{:.0}", threshold * 100.0), cx);
            });
            let lb_url = cx
                .global::<Config>()
                .get()
                .integrations
                .listenbrainz
                .url
                .clone();
            this.listenbrainz_url_input.update(cx, |inp, cx| {
                inp.set_text(lb_url, cx);
            });
            cx.notify();
        })
        .detach();

        cx.observe_global::<ListenbrainzStatus>(|_this, cx| {
            cx.notify();
        })
        .detach();

        cx.observe_global::<LastfmAuthStatus>(|_this, cx| {
            cx.notify();
        })
        .detach();

        let eq = cx.global::<Config>().get().playback.equalizer.clone();
        let element_hover = cx.global::<Variables>().element_hover;
        let text_secondary = cx.global::<Variables>().text_secondary;

        let gain_inputs: Vec<Entity<TextInput>> = (0..10)
            .map(|i| {
                let gain = eq.gains.get(i).copied().unwrap_or(0.0);
                cx.new(|cx| {
                    TextInput::new(cx, "")
                        .with_text(format!("{:.1}", gain))
                        .with_background(element_hover)
                        .with_text_color(text_secondary)
                        .with_height(px(24.0))
                        .centered()
                        .with_validator(|s| {
                            if s.is_empty() {
                                return true;
                            }
                            s.parse::<f32>()
                                .map(|v| (-12.0..=12.0).contains(&v))
                                .unwrap_or(false)
                        })
                })
            })
            .collect();

        let freq_inputs: Vec<Entity<TextInput>> = (0..10)
            .map(|i| {
                let freq = eq.frequencies.get(i).copied().unwrap_or(0);
                cx.new(|cx| {
                    TextInput::new(cx, "")
                        .with_text(format!("{}", freq))
                        .with_background(element_hover)
                        .with_text_color(text_secondary)
                        .with_height(px(24.0))
                        .centered()
                        .with_validator(|s| {
                            if s.is_empty() {
                                return true;
                            }
                            s.parse::<u32>()
                                .map(|v| (20..=20000).contains(&v))
                                .unwrap_or(false)
                        })
                })
            })
            .collect();

        let q_inputs: Vec<Entity<TextInput>> = (0..10)
            .map(|i| {
                let q = eq
                    .q_values
                    .get(i)
                    .copied()
                    .unwrap_or(crate::media::equalizer::Q_DEFAULT);
                cx.new(|cx| {
                    TextInput::new(cx, "")
                        .with_text(format!("{:.2}", q))
                        .with_background(element_hover)
                        .with_text_color(text_secondary)
                        .with_height(px(24.0))
                        .centered()
                        .with_validator(|s| {
                            if s.is_empty() {
                                return true;
                            }
                            s.parse::<f32>()
                                .map(|v| (0.1..=10.0).contains(&v))
                                .unwrap_or(false)
                        })
                })
            })
            .collect();

        for (i, input) in gain_inputs.iter().enumerate() {
            cx.subscribe(input, move |_this, _entity, event, cx| {
                if let InputEvent::Submit(text) = event
                    && let Ok(new_gain) = text.parse::<f32>()
                {
                    let new_gain = new_gain.clamp(-12.0, 12.0);
                    let (enabled, gains, q_values) =
                        cx.update_global::<Config, _>(|config, _cx| {
                            config.set(|s| {
                                if let Some(g) = s.playback.equalizer.gains.get_mut(i) {
                                    *g = new_gain;
                                }
                            });
                            let eq = &config.get().playback.equalizer;
                            (eq.enabled, eq.gains.clone(), eq.q_values.clone())
                        });
                    if enabled {
                        cx.update_global::<Playback, _>(|playback, _cx| {
                            playback.apply_eq_settings(&gains, &q_values);
                        });
                    }
                }
            })
            .detach();
        }

        for (i, input) in q_inputs.iter().enumerate() {
            cx.subscribe(input, move |_this, _entity, event, cx| {
                if let InputEvent::Submit(text) = event
                    && let Ok(new_q) = text.parse::<f32>()
                {
                    let new_q = new_q.clamp(
                        crate::media::equalizer::Q_MIN,
                        crate::media::equalizer::Q_MAX,
                    );
                    let (enabled, gains, q_values) =
                        cx.update_global::<Config, _>(|config, _cx| {
                            config.set(|s| {
                                if let Some(q) = s.playback.equalizer.q_values.get_mut(i) {
                                    *q = new_q;
                                }
                            });
                            let eq = &config.get().playback.equalizer;
                            (eq.enabled, eq.gains.clone(), eq.q_values.clone())
                        });
                    if enabled {
                        cx.update_global::<Playback, _>(|playback, _cx| {
                            playback.apply_eq_settings(&gains, &q_values);
                        });
                    }
                }
            })
            .detach();
        }

        for (i, input) in freq_inputs.iter().enumerate() {
            cx.subscribe(input, move |_this, _entity, event, cx| {
                if let InputEvent::Submit(text) = event
                    && let Ok(new_freq) = text.parse::<i32>()
                {
                    let new_freq = new_freq.clamp(20, 20000);
                    cx.update_global::<Config, _>(|config, _cx| {
                        config.set(|s| {
                            if let Some(f) = s.playback.equalizer.frequencies.get_mut(i) {
                                *f = new_freq;
                            }
                        });
                    });
                    cx.update_global::<Playback, _>(|playback, cx| {
                        let config = cx.global::<Config>().clone();
                        playback.apply_config(&config);
                    });
                }
            })
            .detach();
        }

        let lastfm_threshold = cx
            .global::<Config>()
            .get()
            .integrations
            .lastfm
            .scrobble_threshold;
        let lastfm_threshold_input = cx.new(|cx| {
            TextInput::new(cx, "")
                .with_text(format!("{:.0}", lastfm_threshold * 100.0))
                .with_background(element_hover)
                .with_text_color(text_secondary)
                .with_height(px(24.0))
                .centered()
                .with_validator(|s| {
                    if s.is_empty() {
                        return true;
                    }
                    s.parse::<f32>()
                        .map(|v| (5.0..=100.0).contains(&v))
                        .unwrap_or(false)
                })
        });

        cx.subscribe(&lastfm_threshold_input, move |_this, _entity, event, cx| {
            if let InputEvent::Submit(text) = event
                && let Ok(new_pct) = text.parse::<f32>()
            {
                let new_pct = new_pct.clamp(5.0, 100.0);
                cx.update_global::<Config, _>(|config, _cx| {
                    config.set(|s| s.integrations.lastfm.scrobble_threshold = new_pct / 100.0);
                });
            }
        })
        .detach();

        let listenbrainz_url = cx
            .global::<Config>()
            .get()
            .integrations
            .listenbrainz
            .url
            .clone();
        let listenbrainz_url_input = cx.new(|cx| {
            TextInput::new(cx, ListenbrainzSettings::default().url).with_text(listenbrainz_url)
        });

        cx.subscribe(&listenbrainz_url_input, move |_this, entity, event, cx| {
            if matches!(event, InputEvent::Submit(_) | InputEvent::Blur) {
                let text = entity.read(cx).text().trim().to_string();
                let url = if text.is_empty() {
                    ListenbrainzSettings::default().url
                } else {
                    text
                };
                let unchanged = cx.global::<Config>().get().integrations.listenbrainz.url == url;
                if !unchanged {
                    cx.update_global::<Config, _>(|config, _cx| {
                        config.set(|s| s.integrations.listenbrainz.url = url);
                    });
                }
            }
        })
        .detach();

        let listenbrainz_token_input = cx.new(|cx| TextInput::new(cx, "User token").masked());

        cx.subscribe(
            &listenbrainz_token_input,
            move |_this, entity, event, cx| {
                if let InputEvent::Submit(text) = event {
                    let token = text.trim().to_string();
                    if token.is_empty() {
                        return;
                    }
                    entity.update(cx, |inp, cx| inp.set_text("", cx));
                    start_listenbrainz_connect(cx, token);
                }
            },
        )
        .detach();

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(250))
                    .await;
                let alive = cx
                    .update(|cx| {
                        this.update(cx, |this, cx| {
                            let syncing = cx
                                .try_global::<SyncManager>()
                                .is_some_and(SyncManager::any_syncing);
                            if syncing && this.tab == SettingsTab::Servers {
                                cx.notify();
                            }
                        })
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();

        let mut view = Self {
            tab: SettingsTab::General,
            servers: Vec::new(),
            open_server: None,
            pending_removal: None,
            awaiting_connect: false,
            servers_request: 0,
            gain_inputs,
            freq_inputs,
            q_inputs,
            lastfm_threshold_input,
            listenbrainz_url_input,
            listenbrainz_token_input,
        };
        view.reload_servers(cx);
        view
    }

    fn show_server(&mut self, target: Option<Cuid>, cx: &mut Context<Self>) {
        let server = self
            .servers
            .iter()
            .find(|server| Some(&server.id) == target.as_ref())
            .cloned();
        if let Some(sync) = cx.try_global::<SyncManager>() {
            sync.reset_connect_status();
        }
        self.pending_removal = None;
        self.open_server = Some(OpenServer {
            form: ServerForm::new(server.as_ref(), cx),
            target,
        });
        cx.notify();
    }

    fn toggle_server(&mut self, target: Option<Cuid>, cx: &mut Context<Self>) {
        if self
            .open_server
            .as_ref()
            .is_some_and(|open| open.target == target)
        {
            self.open_server = None;
            cx.notify();
        } else {
            self.show_server(target, cx);
        }
    }

    fn reload_servers(&mut self, cx: &mut Context<Self>) {
        let db = cx.global::<Database>().clone();
        let executor = cx.background_executor().clone();
        self.servers_request += 1;
        let request = self.servers_request;
        cx.spawn(async move |this, cx| {
            let servers = executor.spawn(async move { db.get_servers() }).await;
            let _ = cx.update(|cx| {
                this.update(cx, |this, cx| {
                    if this.servers_request != request {
                        return;
                    }
                    match servers {
                        Ok(servers) => this.servers = servers,
                        Err(e) => error!("failed to load servers: {e}"),
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }
}

impl SettingsView {
    pub fn show_general(&mut self, cx: &mut Context<Self>) {
        self.tab = SettingsTab::General;
        cx.notify();
    }

    pub fn show_about(&mut self, cx: &mut Context<Self>) {
        self.tab = SettingsTab::About;
        cx.notify();
    }

    fn general(&self, variables: &Variables, cx: &App) -> Div {
        let general = cx.global::<Config>().get().general.clone();

        page(variables)
            .child(
                group(variables, "System tray")
                    .child(setting(
                        variables,
                        "Show tray icon",
                        "Control playback from your system tray",
                        Switch::new("tray-icon-switch", general.tray_icon).on_change(
                            move |value, _window, cx| {
                                cx.update_global::<Config, _>(|config, _cx| {
                                    config.set(|s| s.general.tray_icon = value);
                                });
                            },
                        ),
                    ))
                    .when(general.tray_icon, |group| {
                        group.child(setting(
                            variables,
                            "Close to tray",
                            "Keep playing in the tray when the window is closed",
                            Switch::new("close-to-tray-switch", general.close_to_tray).on_change(
                                move |value, _window, cx| {
                                    cx.update_global::<Config, _>(|config, _cx| {
                                        config.set(|s| s.general.close_to_tray = value);
                                    });
                                },
                            ),
                        ))
                    }),
            )
            .child(
                group(variables, "Library")
                    .child(
                        related(variables)
                            .child(setting(
                                variables,
                                "Add music folder",
                                "Vleer scans these folders for songs",
                                Button::new("add-scan-path")
                                    .variant(ButtonVariant::Default)
                                    .icon(icons::PLUS)
                                    .child("Add folder")
                                    .on_click(|_event, window, cx| add_scan_path(window, cx)),
                            ))
                            .child(ScanPathsList),
                    )
                    .child(setting(
                        variables,
                        "Refetch metadata",
                        "Downloads song, album and artist info, genres and artwork from OpenMusicMetadata again for your whole library. Runs in the background and can take a while",
                        Button::new("refetch-metadata")
                            .variant(ButtonVariant::Default)
                            .child("Refetch")
                            .on_click(|_event, _window, cx| {
                                let db = cx.global::<Database>().clone();
                                let scanner = cx.global::<Scanner>().clone();
                                scanner.refetch_metadata(&db);
                            }),
                    )),
            )
    }

    fn appearance(&self, variables: &Variables, cx: &App) -> Div {
        let appearance = cx.global::<Config>().get().appearance.clone();
        let spectrum = appearance.spectrum;

        page(variables)
            .child(group(variables, "Visualizer").child(setting(
                variables,
                "Show playing animation",
                "Animate bars next to the current song",
                Switch::new("visualizer-enabled-switch", appearance.visualizer).on_change(
                    move |value, _window, cx| {
                        cx.update_global::<Config, _>(|config, _cx| {
                            config.set(|s| s.appearance.visualizer = value);
                        });
                        cx.update_global::<Playback, _>(|playback, _cx| {
                            playback.set_visualizer_enabled(value);
                        });
                    },
                ),
            )))
            .child(
                group(variables, "Spectrum")
                    .child(setting(
                        variables,
                        "Show spectrum",
                        "Display live frequency bars in the player",
                        Switch::new("spectrum-enabled-switch", spectrum.enabled).on_change(
                            move |value, _window, cx| {
                                cx.update_global::<Config, _>(|config, _cx| {
                                    config.set(|s| s.appearance.spectrum.enabled = value);
                                });
                                cx.update_global::<Playback, _>(|playback, _cx| {
                                    playback.set_spectrum_enabled(value);
                                });
                            },
                        ),
                    ))
                    .when(spectrum.enabled, |group| {
                        group
                            .child(setting(
                                variables,
                                "Show peak caps",
                                "Keep a marker at the highest point of each bar",
                                Switch::new("spectrum-peak-caps-switch", spectrum.peak_caps)
                                    .on_change(move |value, _window, cx| {
                                        cx.update_global::<Config, _>(|config, _cx| {
                                            config.set(|s| s.appearance.spectrum.peak_caps = value);
                                        });
                                    }),
                            ))
                            .child(setting(
                                variables,
                                "Emphasize beats",
                                "Only react to sudden jumps in volume instead of following it smoothly",
                                Switch::new("spectrum-emphasize-beats-switch", spectrum.emphasize_beats).on_change(
                                    move |value, _window, cx| {
                                        cx.update_global::<Config, _>(|config, _cx| {
                                            config.set(|s| s.appearance.spectrum.emphasize_beats = value);
                                        });
                                    },
                                ),
                            ))
                            .child(setting(
                                variables,
                                "Spectrum detail",
                                "FFT size. Larger shows more bass detail but reacts slower",
                                flex_row().gap(px(variables.padding_8)).children(
                                    FftSize::ALL.into_iter().map(|size| {
                                        Button::new(format!("fft-size-{}", size.samples()))
                                            .variant(if size == spectrum.fft_size {
                                                ButtonVariant::Active
                                            } else {
                                                ButtonVariant::Default
                                            })
                                            .child(size.samples().to_string())
                                            .on_click(move |_event, _window, cx| {
                                                cx.update_global::<Config, _>(|config, _cx| {
                                                    config.set(|s| {
                                                        s.appearance.spectrum.fft_size = size
                                                    });
                                                });
                                            })
                                    }),
                                ),
                            ))
                    }),
            )
            .child(group(variables, "Performance").child(setting(
                variables,
                "Limit frame rate in background",
                "Render at 30 fps while the window is unfocused. Applies after restart",
                Switch::new("throttle-inactive-switch", appearance.throttle_inactive).on_change(
                    move |value, _window, cx| {
                        cx.update_global::<Config, _>(|config, _cx| {
                            config.set(|s| s.appearance.throttle_inactive = value);
                        });
                    },
                ),
            )))
    }

    fn playback(&self, variables: &Variables, cx: &App) -> Div {
        let eq_enabled = cx.global::<Config>().get().playback.equalizer.enabled;

        page(variables).child(
            group(variables, "Equalizer").child(
                related(variables)
                    .child(setting(
                        variables,
                        "Enable equalizer",
                        "Shape the sound with 10 adjustable bands",
                        Switch::new("eq-enabled-switch", eq_enabled).on_change(
                            move |value, _window, cx| {
                                let (gains, q_values) =
                                    cx.update_global::<Config, _>(|config, _cx| {
                                        config.set(|s| s.playback.equalizer.enabled = value);
                                        let eq = &config.get().playback.equalizer;
                                        (eq.gains.clone(), eq.q_values.clone())
                                    });
                                cx.update_global::<Playback, _>(|playback, _cx| {
                                    if value {
                                        playback.apply_eq_settings(&gains, &q_values);
                                    } else {
                                        playback.set_eq_enabled(false);
                                    }
                                });
                            },
                        ),
                    ))
                    .child(EqSection {
                        gain_inputs: self.gain_inputs.clone(),
                        freq_inputs: self.freq_inputs.clone(),
                        q_inputs: self.q_inputs.clone(),
                    }),
            ),
        )
    }

    fn server_row(
        &self,
        variables: &Variables,
        view: &Entity<Self>,
        server: Option<&Server>,
        cx: &App,
    ) -> Div {
        let target = server.map(|server| server.id.clone());
        let key = target
            .as_ref()
            .map_or_else(|| "new".to_string(), Cuid::to_string);
        let open = self
            .open_server
            .as_ref()
            .filter(|open| open.target == target);
        let status = server.and_then(|server| {
            cx.try_global::<SyncManager>()
                .and_then(|sync| sync.status(&server.id))
        });
        let failed = matches!(status, Some(ServerStatus::Failed(_)));
        let ratio = match &status {
            Some(ServerStatus::Syncing(progress)) => progress.ratio.unwrap_or(0.0),
            _ => 0.0,
        };
        let confirming = self
            .pending_removal
            .as_ref()
            .filter(|(id, _)| Some(id) == target.as_ref())
            .map(|(_, counts)| *counts);

        let title = server.map_or_else(|| "New server".to_string(), |server| server.name.clone());
        let detail = match (server, confirming) {
            (_, Some((songs, 0))) => format!("Removing it drops {songs} songs only found here"),
            (_, Some((songs, used))) => format!(
                "Removing it drops {songs} songs only found here. {used} are favorites, pinned or in playlists"
            ),
            (Some(server), None) => server_detail(server, status),
            (None, None) => "Not connected yet".to_string(),
        };

        let text_action = |id: String, label: &'static str| {
            div()
                .id(SharedString::from(id))
                .cursor_pointer()
                .text_color(variables.text_secondary)
                .hover_style(|s| s.text_color(variables.text))
                .child(label)
        };

        let actions = flex_row()
            .items_center()
            .gap(px(variables.padding_16))
            .flex_shrink_0()
            .when(failed, |this| {
                this.child(icon(icons::WARNING).text_color(variables.warning))
            })
            .map(|this| match (target.clone(), confirming) {
                (Some(id), Some(_)) => this
                    .child(text_action(format!("keep-server-{key}"), "Keep").on_click({
                        let view = view.clone();
                        move |_event, _window, cx| {
                            cx.stop_propagation();
                            view.update(cx, |this, cx| {
                                this.pending_removal = None;
                                cx.notify();
                            });
                        }
                    }))
                    .child(
                        text_action(format!("confirm-remove-server-{key}"), "Remove")
                            .text_color(variables.warning)
                            .on_click({
                                let view = view.clone();
                                move |_event, _window, cx| {
                                    cx.stop_propagation();
                                    let db = cx.global::<Database>().clone();
                                    cx.global::<SyncManager>()
                                        .clone()
                                        .remove_server(db, id.clone());
                                    view.update(cx, |this, cx| {
                                        this.pending_removal = None;
                                        this.open_server = None;
                                        cx.notify();
                                    });
                                }
                            }),
                    ),
                (Some(id), None) => {
                    let sync_id = id.clone();
                    this.child(text_action(format!("sync-server-{key}"), "Sync").on_click(
                        move |_event, _window, cx| {
                            cx.stop_propagation();
                            let db = cx.global::<Database>().clone();
                            cx.global::<SyncManager>()
                                .clone()
                                .sync_one(db, sync_id.clone());
                        },
                    ))
                    .child(
                        Button::new(format!("remove-server-{key}"))
                            .icon(icons::X)
                            .m(px(-8.0))
                            .on_click({
                                let view = view.clone();
                                move |_event, _window, cx| {
                                    cx.stop_propagation();
                                    let db = cx.global::<Database>().clone();
                                    let view = view.clone();
                                    let id = id.clone();
                                    cx.spawn(async move |cx| {
                                        let counted = id.clone();
                                        let counts = cx
                                            .background_executor()
                                            .spawn(async move {
                                                db.count_songs_only_on_server(&counted)
                                            })
                                            .await
                                            .unwrap_or_default();
                                        cx.update(|cx| {
                                            view.update(cx, |this, cx| {
                                                this.pending_removal = Some((id, counts));
                                                cx.notify();
                                            })
                                        });
                                    })
                                    .detach();
                                }
                            }),
                    )
                }
                (None, _) => this,
            })
            .child(icon(if open.is_some() {
                icons::ARROW_DOWN
            } else {
                icons::ARROW_RIGHT
            }));

        let header = flex_row()
            .id(SharedString::from(format!("server-row-{key}")))
            .relative()
            .justify_between()
            .items_center()
            .gap(px(variables.padding_16))
            .w_full()
            .p(px(variables.padding_16))
            .bg(variables.element)
            .cursor_pointer()
            .hover_style(|s| s.bg(variables.element_hover))
            .on_click({
                let view = view.clone();
                let target = target.clone();
                move |_event, _window, cx| {
                    view.update(cx, |this, cx| this.toggle_server(target.clone(), cx));
                }
            })
            .child(
                flex_col()
                    .flex_1()
                    .min_w_0()
                    .items_start()
                    .gap(px(variables.padding_8))
                    .child(MiddleTruncate::new(title, variables.text))
                    .child(
                        div()
                            .text_sm()
                            .line_height(px(18.0))
                            .text_color(variables.text_secondary)
                            .child(detail),
                    ),
            )
            .child(actions)
            .when(ratio > 0.0, |this| {
                this.child(
                    div()
                        .absolute()
                        .left_0()
                        .bottom_0()
                        .h(px(2.0))
                        .w(relative(ratio.min(1.0)))
                        .bg(variables.accent),
                )
            });

        flex_col()
            .w_full()
            .child(header)
            .when_some(open, |this, open| {
                this.child(self.server_fields(variables, view, open, cx))
            })
    }

    fn server_fields(
        &self,
        variables: &Variables,
        view: &Entity<Self>,
        open: &OpenServer,
        cx: &App,
    ) -> Div {
        let (status_target, status) = cx
            .try_global::<SyncManager>()
            .map(|sync| sync.connect_status())
            .unwrap_or_default();
        let connect_now = status.clone();
        let status = if status_target == open.target {
            status
        } else {
            ConnectStatus::Idle
        };
        let connecting = matches!(connect_now, ConnectStatus::Connecting);
        let adding = open.target.is_none();
        let (action, hint) = if adding {
            ("Connect", "Signs in and downloads the song list")
        } else {
            ("Save", "Signs in again and syncs")
        };
        let status_text = match status {
            ConnectStatus::Connecting => "Connecting…".to_string(),
            ConnectStatus::Failed(e) => format!("Error: {e}"),
            ConnectStatus::Idle | ConnectStatus::Connected { .. } => hint.to_string(),
        };
        let allow_plain = open.form.allow_plain_password;
        let target = open.target.clone();

        flex_col()
            .w_full()
            .gap(px(variables.padding_16))
            .px(px(variables.padding_16))
            .pt(px(variables.padding_16))
            .child(setting(
                variables,
                "Name",
                "Shown in this list and when you hover a song's source icon",
                input_box(variables, open.form.name.clone()),
            ))
            .child(setting(
                variables,
                "Address",
                if adding {
                    "Any Subsonic or OpenSubsonic server"
                } else {
                    "To use another address, remove this server and add it again"
                },
                input_box(variables, open.form.url.clone()),
            ))
            .child(setting(
                variables,
                "Username",
                "Not needed with an API key",
                input_box(variables, open.form.username.clone()),
            ))
            .child(setting(
                variables,
                "Password",
                "Not needed with an API key",
                input_box(variables, open.form.password.clone()),
            ))
            .child(setting(
                variables,
                "API key",
                "Optional, if your server supports it",
                input_box(variables, open.form.api_key.clone()),
            ))
            .child(setting(
                variables,
                "Allow plain password login",
                "Only for servers without token login. Your password is sent readably, so use https",
                Switch::new("plain-password-switch", allow_plain).on_change({
                    let view = view.clone();
                    move |value, _window, cx| {
                        view.update(cx, |this, cx| {
                            if let Some(open) = this.open_server.as_mut() {
                                open.form.allow_plain_password = value;
                            }
                            cx.notify();
                        });
                    }
                }),
            ))
            .children(open.target.clone().and_then(|id| {
                let server = self.servers.iter().find(|server| server.id == id)?;
                let enabled = server.scrobbles_lastfm || server.scrobbles_listenbrainz;
                Some(setting(
                    variables,
                    "Server scrobbles",
                    "Turn on if this server already forwards your plays to Last.fm or ListenBrainz. Vleer then skips its own submissions for songs from this server",
                    Switch::new("server-scrobbles", enabled).on_change(
                        move |value, _window, cx| {
                            let _ = cx
                                .global::<Database>()
                                .set_server_scrobbles(&id, value, value);
                            cx.set_global(ServersChanged);
                        },
                    ),
                ))
            }))
            .child(setting(
                variables,
                action,
                status_text,
                Button::new("save-server")
                    .variant(if connecting {
                        ButtonVariant::Default
                    } else {
                        ButtonVariant::Accent
                    })
                    .child(action)
                    .on_click({
                        let view = view.clone();
                        move |_event, _window, cx| {
                            let Some(login) = view
                                .read(cx)
                                .open_server
                                .as_ref()
                                .map(|open| open.form.login(cx))
                            else {
                                return;
                            };
                            if cx.global::<SyncManager>().is_connecting() {
                                return;
                            }
                            view.update(cx, |this, _| this.awaiting_connect = true);
                            let db = cx.global::<Database>().clone();
                            cx.global::<SyncManager>()
                                .clone()
                                .save_server(db, target.clone(), login);
                        }
                    }),
            ))
    }

    fn server_settings(&self, variables: &Variables, view: Entity<Self>, cx: &App) -> Div {
        let description = match cx
            .try_global::<SyncManager>()
            .map(|sync| sync.connect_status().1)
        {
            Some(ConnectStatus::Connected {
                secret_file: Some(path),
            }) => format!(
                "No system keyring found, so your login is saved in {}",
                path.display()
            ),
            _ => {
                "Mixes songs and playlists from Subsonic and OpenSubsonic servers into your library"
                    .to_string()
            }
        };
        let adding = self
            .open_server
            .as_ref()
            .is_some_and(|open| open.target.is_none());

        let rows = flex_col()
            .gap(px(variables.padding_8))
            .w_full()
            .children(
                self.servers
                    .iter()
                    .map(|server| self.server_row(variables, &view, Some(server), cx)),
            )
            .when(adding, |this| {
                this.child(self.server_row(variables, &view, None, cx))
            });

        page(variables)
            .child(
                group(variables, "OpenSubsonic").child(
                    related(variables)
                        .child(setting(
                            variables,
                            "Add server",
                            description,
                            Button::new("add-server")
                                .variant(ButtonVariant::Default)
                                .icon(icons::PLUS)
                                .child("Add server")
                                .on_click(move |_event, _window, cx| {
                                    view.update(cx, |this, cx| {
                                        if !this
                                            .open_server
                                            .as_ref()
                                            .is_some_and(|open| open.target.is_none())
                                        {
                                            this.show_server(None, cx);
                                        }
                                    });
                                }),
                        ))
                        .child(rows),
                ),
            )
            .child(self.quality_group(variables, cx))
    }

    fn quality_group(&self, variables: &Variables, cx: &App) -> Group {
        let servers = cx.global::<Config>().get().servers.clone();
        let (count, bytes) = download_usage();
        let usage = if count == 0 {
            "Nothing downloaded yet".to_string()
        } else {
            format!(
                "{count} song{} · {:.1} MB",
                if count == 1 { "" } else { "s" },
                bytes as f64 / 1_048_576.0
            )
        };
        group(variables, "Quality")
            .child(quality_picker(
                variables,
                "stream",
                "Streaming quality",
                "Sound quality when playing songs from a server. Songs that are already smaller stay as they are",
                servers.stream,
                |cx, change| {
                    cx.update_global::<Config, _>(|config, _cx| {
                        config.set(|s| change(&mut s.servers.stream))
                    })
                },
            ))
            .child(quality_picker(
                variables,
                "download",
                "Download quality",
                "Sound quality of downloaded songs. Songs you download stay available offline",
                servers.download,
                |cx, change| {
                    cx.update_global::<Config, _>(|config, _cx| {
                        config.set(|s| change(&mut s.servers.download))
                    })
                },
            ))
            .child(setting(
                variables,
                "Downloads",
                usage,
                Button::new("remove-downloads")
                    .variant(ButtonVariant::Default)
                    .child("Remove all")
                    .on_click(|_event, _window, cx| {
                        let db = cx.global::<Database>().clone();
                        cx.global::<DownloadManager>().clone().remove_all(&db);
                        cx.set_global(LibraryDataChanged);
                    }),
            ))
    }

    fn privacy(&self, variables: &Variables, cx: &App) -> Div {
        let telemetry = cx.global::<Config>().get().privacy.telemetry;

        page(variables).child(
            group(variables, "Telemetry")
                .child(setting(
                    variables,
                    "Share usage statistics",
                    "Sends only OS, app version and song count",
                    Switch::new("telemetry-switch", telemetry).on_change(
                        move |value, _window, cx| {
                            cx.update_global::<Config, _>(|config, _cx| {
                                config.set(|s| s.privacy.telemetry = value);
                            });
                        },
                    ),
                ))
                .child(setting(
                    variables,
                    "View public dashboard",
                    "See exactly what is shared",
                    Button::new("telemetry-dashboard-link")
                        .variant(ButtonVariant::Default)
                        .icon(LINK)
                        .child("Open")
                        .on_click(|_event, _window, cx| cx.open_url(TELEMETRY_DASHBOARD)),
                )),
        )
    }

    fn integrations(&self, variables: &Variables, cx: &App) -> Div {
        let integrations = cx.global::<Config>().get().integrations.clone();
        let lastfm = integrations.lastfm;
        let auth_status = cx.global::<LastfmAuthStatus>().clone();
        let connected = lastfm.session_key.is_some();
        let busy = matches!(
            auth_status,
            LastfmAuthStatus::Connecting | LastfmAuthStatus::WaitingForBrowser
        );
        let status_text = match &auth_status {
            LastfmAuthStatus::Connecting => "Requesting authorization…".to_string(),
            LastfmAuthStatus::WaitingForBrowser => {
                "Waiting for authorization in your browser…".to_string()
            }
            LastfmAuthStatus::Error(e) => format!("Error: {e}"),
            LastfmAuthStatus::Idle => match &lastfm.username {
                Some(name) if connected => format!("Connected as {name}"),
                _ => "Not connected".to_string(),
            },
        };
        let threshold_input = self.lastfm_threshold_input.clone();

        let listenbrainz = integrations.listenbrainz;
        let lb_status = cx.global::<ListenbrainzStatus>().clone();
        let lb_connected = listenbrainz.token.is_some();
        let lb_checking = matches!(lb_status, ListenbrainzStatus::Checking);
        let lb_status_text = match &lb_status {
            ListenbrainzStatus::Checking => "Checking token…".to_string(),
            ListenbrainzStatus::Error(e) => format!("Error: {e}"),
            ListenbrainzStatus::Idle => match &listenbrainz.username {
                Some(name) if lb_connected => format!("Connected as {name}"),
                _ if lb_connected => "Connected".to_string(),
                _ => "Paste your token and press enter".to_string(),
            },
        };

        let discord = group(variables, "Discord").child(setting(
            variables,
            "Show rich presence",
            "Display what you are playing on Discord",
            Switch::new("discord-rpc-switch", integrations.discord.enabled).on_change(
                move |value, _window, cx| {
                    cx.update_global::<Config, _>(|config, _cx| {
                        config.set(|s| s.integrations.discord.enabled = value);
                    });
                },
            ),
        ));

        let scrobbling_group = group(variables, "Scrobbling").child(setting(
            variables,
            "Scrobble point",
            "How much of a song must play before it scrobbles",
            flex_row()
                .gap(px(variables.padding_16))
                .child(
                    slider()
                        .id("lastfm-scrobble-threshold-slider")
                        .w(px(160.0))
                        .h(px(16.0))
                        .render_full(true)
                        .value(lastfm.scrobble_threshold)
                        .on_change({
                            let threshold_input = threshold_input.clone();
                            move |val, _win, cx| {
                                let val = val.clamp(0.05, 1.0);
                                cx.update_global::<Config, _>(|config, _cx| {
                                    config.set(|s| s.integrations.lastfm.scrobble_threshold = val);
                                });
                                threshold_input.update(cx, |inp, cx| {
                                    inp.set_text(format!("{:.0}", val * 100.0), cx);
                                });
                            }
                        }),
                )
                .child(
                    div()
                        .w(px(50.0))
                        .h(px(24.0))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .child(threshold_input),
                )
                .child(div().text_color(variables.text_secondary).child("%")),
        ));

        let listenbrainz_group = group(variables, "ListenBrainz")
            .child(setting(
                variables,
                "Server",
                "ListenBrainz, Koito or Maloja API URL",
                div()
                    .w(px(260.0))
                    .h(px(variables.padding_32))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .child(self.listenbrainz_url_input.clone()),
            ))
            .child(setting(
                variables,
                if lb_connected {
                    "Disconnect account"
                } else {
                    "Connect account"
                },
                lb_status_text,
                if lb_connected {
                    Button::new("listenbrainz-disconnect-btn")
                        .variant(ButtonVariant::Default)
                        .child("Log out")
                        .on_click(move |_event, _window, cx| {
                            cx.update_global::<Config, _>(|config, _cx| {
                                config.set(|s| {
                                    s.integrations.listenbrainz.token = None;
                                    s.integrations.listenbrainz.username = None;
                                });
                            });
                        })
                        .into_any_element()
                } else {
                    div()
                        .w(px(260.0))
                        .h(px(variables.padding_32))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .when(lb_checking, |d| d.opacity(0.5))
                        .child(self.listenbrainz_token_input.clone())
                        .into_any_element()
                },
            ));

        let lastfm_group = group(variables, "Last.fm")
            .when(!LastfmClient::is_configured(), |group| {
                group.child(setting(
                    variables,
                    "Last.fm unavailable",
                    "Last.fm is not configured for this build",
                    div(),
                ))
            })
            .when(LastfmClient::is_configured(), |group| {
                group.child(setting(
                    variables,
                    if connected {
                        "Disconnect account"
                    } else {
                        "Connect account"
                    },
                    status_text,
                    Button::new("lastfm-connect-btn")
                        .variant(if connected || busy {
                            ButtonVariant::Default
                        } else {
                            ButtonVariant::Accent
                        })
                        .child(if connected {
                            "Log out"
                        } else if busy {
                            "Connecting…"
                        } else {
                            "Connect"
                        })
                        .on_click(move |_event, _window, cx| {
                            if busy {
                                return;
                            }
                            if connected {
                                cx.update_global::<Config, _>(|config, _cx| {
                                    config.set(|s| {
                                        s.integrations.lastfm.session_key = None;
                                        s.integrations.lastfm.username = None;
                                    });
                                });
                                return;
                            }
                            start_lastfm_connect(cx);
                        }),
                ))
            });

        page(variables)
            .child(discord)
            .child(scrobbling_group)
            .child(listenbrainz_group)
            .child(lastfm_group)
    }

    fn about(&self, variables: &Variables, cx: &App) -> Div {
        let updates = cx.global::<Config>().get().updates.clone();
        let updater = cx.global::<Updater>().clone();
        let managed_externally = is_managed_externally();
        let status = updater.status();
        let status_text = match &status {
            UpdateStatus::Idle => "Idle".to_string(),
            UpdateStatus::Checking => "Checking…".to_string(),
            UpdateStatus::UpToDate => "Up to date".to_string(),
            UpdateStatus::Available(info) => format!("Update available: {}", info.version),
            UpdateStatus::Downloading => "Downloading…".to_string(),
            UpdateStatus::Installing => "Installing…".to_string(),
            UpdateStatus::Failed(e) => format!("Failed: {e}"),
        };
        let available_info = match status {
            UpdateStatus::Available(info) => Some(info),
            _ => None,
        };

        let header = flex_row()
            .gap(px(variables.padding_24))
            .child(
                img(APP_ICON)
                    .size(px(96.0))
                    .flex_shrink_0()
                    .object_fit(ObjectFit::Contain),
            )
            .child(
                flex_col()
                    .items_start()
                    .gap(px(variables.padding_8))
                    .child(
                        div()
                            .text_color(variables.text)
                            .text_size(px(24.0))
                            .font_weight(FontWeight::BOLD)
                            .child("Vleer"),
                    )
                    .child(
                        flex_col()
                            .items_start()
                            .line_height(px(16.0))
                            .text_color(variables.text_secondary)
                            .child(env!("CARGO_PKG_DESCRIPTION"))
                            .child(env!("CARGO_PKG_LICENSE")),
                    ),
            );

        let link = |id: &'static str, label: &'static str, url: &'static str| {
            Button::new(id)
                .variant(ButtonVariant::Default)
                .icon(LINK)
                .child(label)
                .on_click(move |_event, _window, cx| cx.open_url(url))
        };

        let app = group(variables, "About")
            .child(setting(
                variables,
                "Version",
                format!("Current version: {}", env!("CARGO_PKG_VERSION")),
                div(),
            ))
            .child(setting(
                variables,
                "Source code",
                "Vleer is free and open source on GitHub",
                link("about-github", "GitHub", env!("CARGO_PKG_REPOSITORY")),
            ))
            .child(setting(
                variables,
                "Website",
                "News, downloads and documentation",
                link("about-website", "vleer.app", env!("CARGO_PKG_HOMEPAGE")),
            ));

        let updates_group = group(variables, "Updates")
            .when(managed_externally, |group| {
                group.child(setting(
                    variables,
                    "Updates managed externally",
                    "Use your package manager, or reinstall to update",
                    div(),
                ))
            })
            .when(!managed_externally, |group| {
                group
                    .child(setting(
                        variables,
                        "Check automatically",
                        "Look for new versions on start and every hour",
                        Switch::new("auto-check-switch", updates.auto_check).on_change(
                            move |value, _window, cx| {
                                cx.update_global::<Config, _>(|config, _cx| {
                                    config.set(|s| s.updates.auto_check = value);
                                });
                            },
                        ),
                    ))
                    .child(setting(
                        variables,
                        "Use nightly builds",
                        "Get early builds that may be unstable",
                        Switch::new("nightly-channel-switch", updates.channel.is_nightly())
                            .on_change({
                                let updater = updater.clone();
                                move |value, _window, cx| {
                                    let channel = if value {
                                        UpdateChannel::Nightly
                                    } else {
                                        UpdateChannel::Stable
                                    };
                                    cx.update_global::<Config, _>(|config, _cx| {
                                        config.set(|s| s.updates.channel = channel);
                                    });
                                    run_check_in_background(
                                        updater.clone(),
                                        channel,
                                        cx.background_executor(),
                                    );
                                }
                            }),
                    ))
                    .child(setting(
                        variables,
                        "Check for updates",
                        status_text,
                        Button::new("check-updates-btn")
                            .variant(ButtonVariant::Default)
                            .child("Check now")
                            .on_click({
                                let updater = updater.clone();
                                move |_event, _window, cx| {
                                    let channel = cx.global::<Config>().get().updates.channel;
                                    run_check_in_background(
                                        updater.clone(),
                                        channel,
                                        cx.background_executor(),
                                    );
                                }
                            }),
                    ))
            });

        let available_group = available_info.map(|info| {
            let version = format!("v{}", info.version.trim_start_matches('v'));
            group(variables, "Update available").child(setting(
                variables,
                format!("{version} is ready to install"),
                "Vleer will download the update and restart",
                Button::new("install-update-btn")
                    .variant(ButtonVariant::Accent)
                    .child("Install & restart")
                    .on_click({
                        let updater = updater.clone();
                        move |_event, _window, _cx| {
                            let info = info.clone();
                            let updater = updater.clone();
                            std::thread::spawn(move || {
                                let path = match updater.download(&info) {
                                    Ok(p) => p,
                                    Err(e) => {
                                        tracing::error!("download failed: {e:#}");
                                        return;
                                    }
                                };
                                if let Err(e) = updater.install_and_exit(&path) {
                                    tracing::error!("install failed: {e}");
                                }
                            });
                        }
                    }),
            ))
        });

        page(variables)
            .child(header)
            .children(available_group)
            .child(app)
            .child(updates_group)
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let variables = *cx.global::<Variables>();
        let current = self.tab;

        let tabs: Div = flex_row()
            .gap(px(variables.padding_8))
            .items_stretch()
            .children(SettingsTab::ALL.map(|tab| {
                Button::new(format!("settings-tab-{}", tab.id()))
                    .variant(if tab == current {
                        ButtonVariant::Active
                    } else {
                        ButtonVariant::Default
                    })
                    .child(tab.label())
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.tab = tab;
                        cx.notify();
                    }))
            }));

        let content = match current {
            SettingsTab::General => self.general(&variables, cx),
            SettingsTab::Appearance => self.appearance(&variables, cx),
            SettingsTab::Playback => self.playback(&variables, cx),
            SettingsTab::Servers => self.server_settings(&variables, cx.entity(), cx),
            SettingsTab::Privacy => self.privacy(&variables, cx),
            SettingsTab::Integrations => self.integrations(&variables, cx),
            SettingsTab::About => self.about(&variables, cx),
        };

        div()
            .flex_1()
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                flex_col()
                    .p(px(variables.padding_24))
                    .gap(px(variables.padding_24))
                    .child(tabs)
                    .child(content),
            )
    }
}
