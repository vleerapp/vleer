use gpui::{Context, Entity, IntoElement, Render, prelude::FluentBuilder as _, *};

use crate::data::config::{Config, FftSize, ListenbrainzSettings, QualitySetting, UpdateChannel};
use crate::data::db::Database;
use crate::data::downloads::DownloadManager;
use crate::data::models::{Cuid, Server, ServerKind, SourceBadge};
use crate::data::scanner::{Scanner, expand_tilde, missing_count_in};
use crate::data::streaming::APPLE_PLAYABLE;
use crate::data::sync::{AppleLogin, ConnectStatus, Login, ServerStatus, SyncManager};
use crate::media::playback::Playback;
use crate::services::lastfm::{LastfmAuthStatus, LastfmClient};
use crate::services::listenbrainz::{ListenbrainzClient, ListenbrainzStatus};
use crate::ui::components::button::{Button, ButtonVariant};
use crate::ui::components::context_menu::{LibraryDataChanged, QueueChanged, ServersChanged};
use crate::ui::components::div::{MiddleTruncate, flex_col, flex_row};
use crate::ui::components::icons::{self, LINK, source_badge};
use crate::ui::components::input::{InputEvent, TextInput};
use crate::ui::components::nav::open_missing_songs;
use crate::ui::components::scrollbar::ScrollableElement;
use crate::ui::components::select::Select;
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
    Library,
    Playback,
    Integrations,
}

impl SettingsTab {
    const ALL: [Self; 4] = [
        Self::General,
        Self::Library,
        Self::Playback,
        Self::Integrations,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Library => "library",
            Self::Playback => "playback",
            Self::Integrations => "integrations",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Library => "Library",
            Self::Playback => "Playback",
            Self::Integrations => "Integrations",
        }
    }
}

fn setting(
    variables: &Variables,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    control: impl IntoElement,
) -> Div {
    let description: SharedString = description.into();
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
                .when(!description.is_empty(), |this| {
                    this.child(
                        div()
                            .text_sm()
                            .line_height(px(18.0))
                            .text_color(variables.text_secondary)
                            .child(description),
                    )
                }),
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
                    .child(source_badge(&SourceBadge::local(), &variables))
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
                                    .hover(|s| s.text_color(variables.text))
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum LoginMethod {
    Password,
    Key,
}

struct ServerForm {
    name: Entity<TextInput>,
    url: Entity<TextInput>,
    username: Entity<TextInput>,
    password: Entity<TextInput>,
    key: Entity<TextInput>,
    method: LoginMethod,
    allow_plain_password: bool,
}

struct OpenServer {
    target: Option<Cuid>,
    kind: ServerKind,
    plain_password_offered: bool,
    form: ServerForm,
}

impl ServerForm {
    fn new(kind: ServerKind, server: Option<&Server>, cx: &mut Context<SettingsView>) -> Self {
        let apple = kind == ServerKind::Apple;
        let text = |value: Option<&String>| value.cloned().unwrap_or_default();
        let username = text(server.and_then(|server| server.username.as_ref()));
        let method = match server {
            _ if apple && !APPLE_PLAYABLE => LoginMethod::Key,
            Some(_) if apple && username.is_empty() => LoginMethod::Key,
            Some(server) if server.auth == "apikey" => LoginMethod::Key,
            _ => LoginMethod::Password,
        };
        let keeps = |used: LoginMethod| {
            server.is_some() && method == used && (!apple || used == LoginMethod::Password)
        };
        let password = if keeps(LoginMethod::Password) {
            "Leave empty to keep"
        } else {
            "Password"
        };
        let key = if keeps(LoginMethod::Key) {
            "Leave empty to keep"
        } else if apple {
            "media-user-token"
        } else {
            "API key"
        };
        let user_hint = if apple { "Email" } else { "Username" };
        let name = text(server.map(|server| &server.name));
        let url = text(server.map(|server| &server.url));
        let form = Self {
            name: cx.new(|cx| TextInput::new(cx, "Defaults to the address").with_text(name)),
            url: cx.new(|cx| TextInput::new(cx, "https://music.example.com").with_text(url)),
            username: cx.new(|cx| TextInput::new(cx, user_hint).with_text(username)),
            password: cx.new(|cx| TextInput::new(cx, password).masked()),
            key: cx.new(|cx| TextInput::new(cx, key).masked()),
            method,
            allow_plain_password: server.is_some_and(|server| server.auth == "password"),
        };
        for input in [
            &form.name,
            &form.url,
            &form.username,
            &form.password,
            &form.key,
        ] {
            cx.observe(input, |_, _, cx| cx.notify()).detach();
            cx.subscribe(input, |this, _, event, cx| {
                if let InputEvent::Submit(_) = event {
                    this.submit_login(cx);
                }
            })
            .detach();
        }
        form
    }

    fn login(&self, cx: &App) -> Login {
        let text = |input: &Entity<TextInput>| input.read(cx).text().trim().to_string();
        let (username, password, api_key) = match self.method {
            LoginMethod::Password => (
                text(&self.username),
                self.password.read(cx).text().to_string(),
                String::new(),
            ),
            LoginMethod::Key => (String::new(), String::new(), text(&self.key)),
        };
        Login {
            name: text(&self.name),
            url: text(&self.url),
            username,
            password,
            api_key,
            allow_plain_password: self.method == LoginMethod::Password && self.allow_plain_password,
        }
    }

    fn apple_login(&self, cx: &App) -> AppleLogin {
        let login = self.login(cx);
        match self.method {
            LoginMethod::Password => AppleLogin::Account {
                apple_id: login.username,
                password: login.password,
            },
            LoginMethod::Key => AppleLogin::MusicToken(login.api_key),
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
    let format_label = |format: &str| {
        if format == "original" {
            "Original".to_string()
        } else {
            format.to_uppercase()
        }
    };
    let selected_format = if current.is_original() {
        "original"
    } else {
        current.format.as_str()
    };
    let bitrate = div()
        .when(current.is_original(), |this| this.invisible())
        .child(
            Select::new(format!("{id}-bitrate"), format!("{} kbps", current.bitrate))
                .options(QualitySetting::BITRATES.map(|bitrate| format!("{bitrate} kbps")))
                .selected(
                    QualitySetting::BITRATES
                        .iter()
                        .position(|bitrate| *bitrate == current.bitrate),
                )
                .on_change(move |index, _window, cx| {
                    let bitrate = QualitySetting::BITRATES[index];
                    apply(cx, Box::new(move |quality| quality.bitrate = bitrate))
                }),
        );
    let format = Select::new(format!("{id}-format"), format_label(selected_format))
        .options(QualitySetting::FORMATS.map(format_label))
        .selected(
            QualitySetting::FORMATS
                .iter()
                .position(|format| *format == selected_format),
        )
        .on_change(move |index, _window, cx| {
            let format = QualitySetting::FORMATS[index];
            apply(
                cx,
                Box::new(move |quality| quality.format = format.to_string()),
            )
        });
    setting(
        variables,
        title,
        description,
        flex_row()
            .gap(px(variables.padding_8))
            .child(bitrate)
            .child(format),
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
        None => {
            let state = if server.last_synced.is_none() {
                "Not synced yet".to_string()
            } else {
                songs
            };
            match &server.username {
                _ if server.kind.has_address() => format!("{} · {state}", server.url),
                Some(email) => format!("{email} · {state}"),
                None => state,
            }
        }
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
            if status.needs_plain_password()
                && let Some(open) = this.open_server.as_mut()
            {
                open.plain_password_offered = true;
            }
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
                            if syncing && this.tab == SettingsTab::Library {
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

    fn show_login(&mut self, kind: ServerKind, target: Option<Cuid>, cx: &mut Context<Self>) {
        let server = self
            .servers
            .iter()
            .find(|server| Some(&server.id) == target.as_ref())
            .cloned();
        if let Some(sync) = cx.try_global::<SyncManager>() {
            sync.reset_connect_status();
        }
        self.pending_removal = None;
        let form = ServerForm::new(kind, server.as_ref(), cx);
        self.open_server = Some(OpenServer {
            target,
            kind,
            plain_password_offered: form.allow_plain_password,
            form,
        });
        cx.notify();
    }

    fn close_login(&mut self, cx: &mut Context<Self>) {
        self.open_server = None;
        self.awaiting_connect = false;
        cx.notify();
    }

    fn login_ready(&self, open: &OpenServer, cx: &App) -> bool {
        let login = open.form.login(cx);
        let saved = self
            .servers
            .iter()
            .find(|server| Some(&server.id) == open.target.as_ref());
        let same_method = saved.is_some_and(|server| match (open.kind, open.form.method) {
            (ServerKind::Apple, LoginMethod::Key) => false,
            (ServerKind::Apple, LoginMethod::Password) => {
                server.username.as_deref() == Some(login.username.as_str())
            }
            (ServerKind::Subsonic, LoginMethod::Key) => server.auth == "apikey",
            (ServerKind::Subsonic, LoginMethod::Password) => server.auth != "apikey",
        });
        let secret = match open.form.method {
            LoginMethod::Password => &login.password,
            LoginMethod::Key => &login.api_key,
        };
        let named = open.form.method == LoginMethod::Key || !login.username.is_empty();
        let addressed = open.kind == ServerKind::Apple || !login.url.is_empty();
        addressed && named && (!secret.is_empty() || same_method)
    }

    fn submit_login(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.open_server.as_ref() else {
            return;
        };
        let sync = cx.global::<SyncManager>().clone();
        if sync.is_connecting() || !self.login_ready(open, cx) {
            return;
        }
        let db = cx.global::<Database>().clone();
        let target = open.target.clone();
        match open.kind {
            ServerKind::Apple => sync.connect_apple(db, target, open.form.apple_login(cx)),
            ServerKind::Subsonic => sync.save_server(db, target, open.form.login(cx)),
        }
        self.awaiting_connect = true;
        cx.notify();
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

    fn tray_group(&self, variables: &Variables, cx: &App) -> Group {
        let general = cx.global::<Config>().get().general.clone();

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
            })
    }

    fn library(&self, variables: &Variables, view: Entity<Self>, cx: &App) -> Div {
        page(variables)
            .child(
                group(variables, "Music folders")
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
            .children(
                [ServerKind::Subsonic, ServerKind::Apple]
                    .map(|kind| self.source_group(kind, variables, &view, cx)),
            )
            .children(self.downloads_group(variables))
    }

    fn visuals(&self, variables: &Variables, cx: &App) -> Div {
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
                                "Transient emphasis",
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
                                Select::new("fft-size", spectrum.fft_size.label())
                                    .width(240.0)
                                    .options(FftSize::ALL.map(FftSize::label))
                                    .selected(
                                        FftSize::ALL
                                            .iter()
                                            .position(|size| *size == spectrum.fft_size),
                                    )
                                    .on_change(|index, _window, cx| {
                                        let size = FftSize::ALL[index];
                                        cx.update_global::<Config, _>(|config, _cx| {
                                            config.set(|s| s.appearance.spectrum.fft_size = size);
                                        });
                                    }),
                            ))
                    }),
            )
    }

    fn performance_group(&self, variables: &Variables, cx: &App) -> Group {
        let appearance = cx.global::<Config>().get().appearance.clone();

        group(variables, "Performance").child(setting(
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
        ))
    }

    fn playback(&self, variables: &Variables, cx: &App) -> Div {
        let eq_enabled = cx.global::<Config>().get().playback.equalizer.enabled;

        page(variables)
            .when(
                self.servers
                    .iter()
                    .any(|server| server.kind == ServerKind::Subsonic),
                |page| page.child(self.quality_group(variables, cx)),
            )
            .child(self.visuals(variables, cx))
            .child(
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
                        .when(eq_enabled, |this| {
                            this.child(EqSection {
                                gain_inputs: self.gain_inputs.clone(),
                                freq_inputs: self.freq_inputs.clone(),
                                q_inputs: self.q_inputs.clone(),
                            })
                        }),
                ),
            )
    }

    fn server_row(
        &self,
        variables: &Variables,
        view: &Entity<Self>,
        server: &Server,
        cx: &App,
    ) -> Div {
        let id = server.id.clone();
        let kind = server.kind;
        let apple = kind == ServerKind::Apple;
        let status = cx
            .try_global::<SyncManager>()
            .and_then(|sync| sync.status(&id));
        let failed = matches!(status, Some(ServerStatus::Failed(_)));
        let syncing = matches!(status, Some(ServerStatus::Syncing(_)));
        let ratio = match &status {
            Some(ServerStatus::Syncing(progress)) => progress.ratio.unwrap_or(0.0),
            _ => 0.0,
        };
        let confirming = self
            .pending_removal
            .as_ref()
            .filter(|(pending, _)| *pending == id)
            .map(|(_, counts)| *counts);
        let detail = match confirming {
            Some((songs, 0)) => format!("Drops {songs} songs only found here"),
            Some((songs, used)) => format!(
                "Drops {songs} songs only found here. {used} are favorites, pinned or in playlists"
            ),
            None => server_detail(server, status),
        };
        let detail_color = if failed && confirming.is_none() {
            variables.warning
        } else {
            variables.text_secondary
        };
        let remove_label = if apple { "Sign out" } else { "Remove" };

        let text_action = |action: &str, label: &'static str| {
            div()
                .id(SharedString::from(format!("{action}-server-{id}")))
                .cursor_pointer()
                .text_color(variables.text_secondary)
                .hover(|s| s.text_color(variables.text))
                .child(label)
        };

        let actions = flex_row()
            .items_center()
            .gap(px(variables.padding_16))
            .flex_shrink_0()
            .map(|this| {
                if confirming.is_some() {
                    return this
                        .child(text_action("keep", "Cancel").on_click({
                            let view = view.clone();
                            move |_event, _window, cx| {
                                view.update(cx, |this, cx| {
                                    this.pending_removal = None;
                                    cx.notify();
                                });
                            }
                        }))
                        .child(
                            text_action("confirm-remove", remove_label)
                                .text_color(variables.warning)
                                .on_click({
                                    let view = view.clone();
                                    let id = id.clone();
                                    move |_event, _window, cx| {
                                        let db = cx.global::<Database>().clone();
                                        cx.global::<SyncManager>()
                                            .clone()
                                            .remove_server(db, id.clone());
                                        view.update(cx, |this, cx| {
                                            this.pending_removal = None;
                                            cx.notify();
                                        });
                                    }
                                }),
                        );
                }
                this.when(!syncing, |this| {
                    this.child(text_action("sync", "Sync").on_click({
                        let id = id.clone();
                        move |_event, _window, cx| {
                            let db = cx.global::<Database>().clone();
                            cx.global::<SyncManager>().clone().sync_one(db, id.clone());
                        }
                    }))
                })
                .when(!apple || APPLE_PLAYABLE || failed, |this| {
                    let label = match (apple, failed) {
                        (false, _) => "Edit",
                        (true, true) => "Sign in again",
                        (true, false) => "Change login",
                    };
                    this.child(text_action("edit", label).on_click({
                        let view = view.clone();
                        let id = id.clone();
                        move |_event, _window, cx| {
                            view.update(cx, |this, cx| {
                                this.show_login(kind, Some(id.clone()), cx);
                            });
                        }
                    }))
                })
                .child(text_action("remove", remove_label).on_click({
                    let view = view.clone();
                    let id = id.clone();
                    move |_event, _window, cx| {
                        let db = cx.global::<Database>().clone();
                        let view = view.clone();
                        let id = id.clone();
                        cx.spawn(async move |cx| {
                            let counted = id.clone();
                            let counts = cx
                                .background_executor()
                                .spawn(async move { db.count_songs_only_on_server(&counted) })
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
                }))
            });

        flex_row()
            .relative()
            .justify_between()
            .items_center()
            .gap(px(variables.padding_16))
            .w_full()
            .p(px(variables.padding_16))
            .bg(variables.element)
            .child(
                flex_col()
                    .flex_1()
                    .min_w_0()
                    .items_start()
                    .gap(px(variables.padding_8))
                    .child(source_badge(
                        &SourceBadge::server(
                            &cx.global::<Database>().source_tag(&server.name, kind),
                        ),
                        variables,
                    ))
                    .child(
                        div()
                            .text_sm()
                            .line_height(px(18.0))
                            .text_color(detail_color)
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
            })
    }

    fn method_row(
        &self,
        variables: &Variables,
        view: &Entity<Self>,
        open: &OpenServer,
        [password_label, key_label]: [&'static str; 2],
        description: &'static str,
    ) -> Div {
        setting(
            variables,
            "Sign in with",
            description,
            flex_row().gap(px(variables.padding_8)).children(
                [
                    (LoginMethod::Password, "login-password", password_label),
                    (LoginMethod::Key, "login-key", key_label),
                ]
                .map(|(method, id, label)| {
                    let view = view.clone();
                    Button::new(id)
                        .variant(if method == open.form.method {
                            ButtonVariant::Active
                        } else {
                            ButtonVariant::Default
                        })
                        .child(label)
                        .on_click(move |_event, _window, cx| {
                            view.update(cx, |this, cx| {
                                if let Some(open) = this.open_server.as_mut() {
                                    open.form.method = method;
                                }
                                if let Some(sync) = cx.try_global::<SyncManager>()
                                    && !sync.is_connecting()
                                {
                                    sync.reset_connect_status();
                                }
                                cx.notify();
                            });
                        })
                }),
            ),
        )
    }

    fn apple_fields(&self, variables: &Variables, view: &Entity<Self>, open: &OpenServer) -> Group {
        let form = &open.form;
        group(variables, "Login")
            .when(APPLE_PLAYABLE, |group| {
                group.child(self.method_row(
                    variables,
                    view,
                    open,
                    ["Email", "Music token"],
                    match form.method {
                        LoginMethod::Password => "Library, search and playback",
                        LoginMethod::Key => "Library and search, without playback",
                    },
                ))
            })
            .map(|group| match form.method {
                LoginMethod::Password => group
                    .child(setting(
                        variables,
                        "Email",
                        "The one you use for Apple Music",
                        input_box(variables, form.username.clone()),
                    ))
                    .child(setting(
                        variables,
                        "Password",
                        "Apple may ask you for a verification code",
                        input_box(variables, form.password.clone()),
                    )),
                LoginMethod::Key => group.child(self.apple_token_row(variables)).child(setting(
                    variables,
                    "Music token",
                    "Paste the copied value here",
                    input_box(variables, form.key.clone()),
                )),
            })
    }

    fn apple_token_row(&self, variables: &Variables) -> impl IntoElement {
        setting(
            variables,
            "Get your token",
            "Sign in on the website, open your browser's developer tools and copy the media-user-token cookie",
            Button::new("open-apple-music")
                .variant(ButtonVariant::Default)
                .icon(LINK)
                .child("Open website")
                .on_click(|_event, _window, cx| cx.open_url("https://music.apple.com")),
        )
    }

    fn server_fields(
        &self,
        variables: &Variables,
        view: &Entity<Self>,
        open: &OpenServer,
        cx: &App,
    ) -> Div {
        let form = &open.form;
        let allow_plain = form.allow_plain_password;
        let integrations = &cx.global::<Config>().get().integrations;
        let scrobbling =
            integrations.lastfm.session_key.is_some() || integrations.listenbrainz.token.is_some();
        let saved = self
            .servers
            .iter()
            .find(|server| Some(&server.id) == open.target.as_ref());

        page(variables)
            .child(
                group(variables, "Server")
                    .when(saved.is_none(), |group| {
                        group.child(setting(
                            variables,
                            "Address",
                            "Any Subsonic or OpenSubsonic server",
                            input_box(variables, form.url.clone()),
                        ))
                    })
                    .child(setting(
                        variables,
                        "Name",
                        "Shown on the source badge",
                        input_box(variables, form.name.clone()),
                    ))
                    .when_some(saved.filter(|_| scrobbling), |group, server| {
                        let id = server.id.clone();
                        group.child(setting(
                            variables,
                            "Server scrobbles",
                            "Turn on if this server already forwards your plays, so they are not counted twice",
                            Switch::new("server-scrobbles", server.scrobbles).on_change(
                                move |value, _window, cx| {
                                    let _ = cx
                                        .global::<Database>()
                                        .set_server_scrobbles(&id, value);
                                    crate::ui::core_glue::save_server_config(cx);
                                    cx.set_global(ServersChanged);
                                },
                            ),
                        ))
                    }),
            )
            .child(
                group(variables, "Login")
                    .child(self.method_row(
                        variables,
                        view,
                        open,
                        ["Password", "API key"],
                        match form.method {
                            LoginMethod::Password => "Your account on this server",
                            LoginMethod::Key => "Only if your server supports it",
                        },
                    ))
                    .map(|group| match form.method {
                        LoginMethod::Password => group
                            .child(setting(
                                variables,
                                "Username",
                                "",
                                input_box(variables, form.username.clone()),
                            ))
                            .child(setting(
                                variables,
                                "Password",
                                "",
                                input_box(variables, form.password.clone()),
                            ))
                            .when(open.plain_password_offered, |group| {
                                group.child(setting(
                                    variables,
                                    "Allow plain password login",
                                    "This server needs your password sent readably, so use https",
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
                            }),
                        LoginMethod::Key => group.child(setting(
                            variables,
                            "API key",
                            "",
                            input_box(variables, form.key.clone()),
                        )),
                    }),
            )
    }

    fn login_page(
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
        let connecting = matches!(status, ConnectStatus::Connecting);
        let ready = !connecting && self.login_ready(open, cx);
        let (title, action) = match (open.kind, open.target.is_some()) {
            (ServerKind::Apple, _) => ("Apple Music", "Sign in"),
            (ServerKind::Subsonic, false) => ("Add server", "Connect"),
            (ServerKind::Subsonic, true) => ("Edit server", "Save"),
        };
        let failure = match status {
            ConnectStatus::Failed(e) if status_target == open.target => Some(e),
            _ => None,
        };
        let close = |view: &Entity<Self>| {
            let view = view.clone();
            move |_event: &ClickEvent, _window: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| this.close_login(cx));
            }
        };

        page(variables)
            .child(
                flex_row()
                    .items_center()
                    .gap(px(variables.padding_8))
                    .child(
                        Button::new("close-login")
                            .icon(icons::ARROW_LEFT)
                            .ml(px(-8.0))
                            .on_click(close(view)),
                    )
                    .child(
                        div()
                            .text_size(px(18.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(variables.text)
                            .child(title),
                    ),
            )
            .map(|page| match open.kind {
                ServerKind::Apple => page.child(self.apple_fields(variables, view, open)),
                ServerKind::Subsonic => page.child(self.server_fields(variables, view, open, cx)),
            })
            .child(
                flex_row()
                    .justify_end()
                    .items_center()
                    .gap(px(variables.padding_8))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .line_height(px(18.0))
                            .text_color(variables.warning)
                            .children(failure),
                    )
                    .child(
                        Button::new("cancel-login")
                            .variant(ButtonVariant::Default)
                            .child("Cancel")
                            .on_click(close(view)),
                    )
                    .child(
                        Button::new("submit-login")
                            .variant(if ready {
                                ButtonVariant::Accent
                            } else {
                                ButtonVariant::Default
                            })
                            .disabled(!ready)
                            .when(!ready, |this| this.opacity(0.5))
                            .child(if connecting { "Connecting…" } else { action })
                            .on_click({
                                let view = view.clone();
                                move |_event, _window, cx| {
                                    view.update(cx, |this, cx| this.submit_login(cx));
                                }
                            }),
                    ),
            )
    }

    fn downloads_group(&self, variables: &Variables) -> Option<Group> {
        let (count, bytes) = download_usage();
        (count > 0).then(|| {
            group(variables, "Downloads").child(setting(
                variables,
                "Downloaded songs",
                format!(
                    "{count} song{} · {:.1} MB",
                    if count == 1 { "" } else { "s" },
                    bytes as f64 / 1_048_576.0
                ),
                Button::new("remove-downloads")
                    .variant(ButtonVariant::Default)
                    .child("Remove all")
                    .on_click(|_event, _window, cx| {
                        let db = cx.global::<Database>().clone();
                        cx.global::<DownloadManager>().clone().remove_all(&db);
                        cx.set_global(LibraryDataChanged);
                    }),
            ))
        })
    }

    fn source_group(
        &self,
        kind: ServerKind,
        variables: &Variables,
        view: &Entity<Self>,
        cx: &App,
    ) -> Group {
        let servers: Vec<&Server> = self
            .servers
            .iter()
            .filter(|server| server.kind == kind)
            .filter(|server| {
                cx.try_global::<SyncManager>()
                    .is_none_or(|sync| !sync.is_removing(&server.id))
            })
            .collect();
        let open_login = {
            let view = view.clone();
            move |_event: &ClickEvent, _window: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| this.show_login(kind, None, cx));
            }
        };
        let (title, add_row) = match kind {
            ServerKind::Subsonic => {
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
                    _ => "Mixes songs and playlists from Subsonic and OpenSubsonic servers into your library"
                        .to_string(),
                };
                let add_row = setting(
                    variables,
                    "Add server",
                    description,
                    Button::new("add-server")
                        .variant(ButtonVariant::Default)
                        .icon(icons::PLUS)
                        .child("Add server")
                        .on_click(open_login),
                );
                ("OpenSubsonic", Some(add_row))
            }
            ServerKind::Apple => {
                let sign_in_row = servers.is_empty().then(|| {
                    setting(
                        variables,
                        "Not signed in",
                        "Adds your Apple Music library, search and recommendations",
                        Button::new("sign-in-apple")
                            .variant(ButtonVariant::Default)
                            .child("Sign in")
                            .on_click(open_login),
                    )
                });
                ("Apple Music", sign_in_row)
            }
        };

        group(variables, title).child(related(variables).children(add_row).when(
            !servers.is_empty(),
            |this| {
                this.child(
                    flex_col().gap(px(variables.padding_8)).w_full().children(
                        servers
                            .into_iter()
                            .map(|server| self.server_row(variables, view, server, cx)),
                    ),
                )
            },
        ))
    }

    fn quality_group(&self, variables: &Variables, cx: &App) -> Group {
        let servers = cx.global::<Config>().get().servers.clone();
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
    }

    fn privacy_group(&self, variables: &Variables, cx: &App) -> Group {
        let telemetry = cx.global::<Config>().get().privacy.telemetry;

        group(variables, "Telemetry")
            .child(setting(
                variables,
                "Share usage statistics",
                "Sends only OS, app version and song count",
                Switch::new("telemetry-switch", telemetry).on_change(move |value, _window, cx| {
                    cx.update_global::<Config, _>(|config, _cx| {
                        config.set(|s| s.privacy.telemetry = value);
                    });
                }),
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
            ))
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
            .when(!lb_connected, |group| {
                group.child(setting(
                    variables,
                    "Server",
                    "ListenBrainz, Koito or Maloja API URL",
                    input_box(variables, self.listenbrainz_url_input.clone()),
                ))
            })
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

        let lastfm_group = LastfmClient::is_configured().then(|| {
            group(variables, "Last.fm").child(setting(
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
            .children(lastfm_group)
            .child(listenbrainz_group)
            .when(connected || lb_connected, |page| {
                page.child(scrobbling_group)
            })
    }

    fn general(&self, variables: &Variables, cx: &App) -> Div {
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
            .children(available_group)
            .child(self.tray_group(variables, cx))
            .child(self.performance_group(variables, cx))
            .child(updates_group)
            .child(self.privacy_group(variables, cx))
            .child(header)
            .child(app)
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
                        this.close_login(cx);
                    }))
            }));

        let view = cx.entity();
        let login = self
            .open_server
            .as_ref()
            .filter(|_| current == SettingsTab::Library);
        let content = match current {
            _ if let Some(open) = login => self.login_page(&variables, &view, open, cx),
            SettingsTab::General => self.general(&variables, cx),
            SettingsTab::Library => self.library(&variables, view, cx),
            SettingsTab::Playback => self.playback(&variables, cx),
            SettingsTab::Integrations => self.integrations(&variables, cx),
        };

        div()
            .flex_1()
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .page()
            .child(
                flex_col()
                    .p(px(variables.padding_24))
                    .gap(px(variables.padding_24))
                    .child(tabs)
                    .child(content),
            )
    }
}
