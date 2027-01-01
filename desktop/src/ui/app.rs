use crate::discord_rpc::DiscordPresence;
use crate::ui::components::scrollbar::PageScroll;
use anyhow::Ok;
use futures::StreamExt;
use gpui::prelude::FluentBuilder;
use gpui::*;
use gpui_platform::application;
use std::sync::Arc;
use std::{collections::HashMap, rc::Rc, time::Duration};
use tracing::{debug, error};

use crate::{
    data::{
        config::Config, db::Database, scanner::Scanner, sync::SyncManager, telemetry::Telemetry,
    },
    executor::Executor,
    media::{playback::Playback, queue::Queue},
    media_controls::MediaController,
    services::{
        lastfm::{LastfmAuthStatus, LastfmClient, LastfmScrobbler},
        listenbrainz::{ListenbrainzClient, ListenbrainzStatus},
        lrclib::LrclibClient,
    },
    tray,
    ui::{
        assets::{
            VleerAssetSource,
            image_cache::{chrome_image_cache, view_image_cache},
        },
        components::{
            card::ViewportWidth,
            context_menu::{
                BackgroundUiEvent, BackgroundUiNotifier, CoversChanged, HomeDataChanged,
                LibraryDataChanged, PinnedItemsChanged, QueueChanged, ServersChanged,
            },
            div::{flex_col, flex_row},
            input::bind_input_keys,
            pane::pane,
            progress_bar::PageLoadBar,
            scrollbar::{Scrollbar, ScrollbarAxis, set_vertical_pin},
            scroller::modifier_wheel_horizontal,
            titlebar::{
                Titlebar, content_top_padding, history_buttons, macos_titlebar_height,
                titlebar_visible, traffic_light_position,
            },
        },
        hotkeys::register_actions,
        layout::{
            SidePanel,
            library::{Library, Search},
            lyrics::LyricsPane,
            navbar::{self, Navbar, NavbarProgressBar},
            player::Player,
            queue::QueuePane,
        },
        variables::Variables,
        views::{
            ActiveView, AppView, NavEntry, NavHistory, NavState, SelectedAlbum, SelectedArtist,
            SelectedCatalog, SelectedPlaylist, SelectedSource, SettingsView, ViewRegistry,
        },
    },
    updater::{UpdateStatus, Updater},
};

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn trim_heap_periodically(cx: &mut App) {
    let executor = cx.background_executor().clone();
    cx.background_executor()
        .spawn(async move {
            let mut delay = Duration::from_secs(5);
            loop {
                executor.timer(delay).await;
                unsafe { libc::malloc_trim(0) };
                delay = Duration::from_secs(60);
            }
        })
        .detach();
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn trim_heap_periodically(_cx: &mut App) {}

const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);

pub(crate) struct MainWindow {
    library: Entity<Library>,
    navbar: Entity<Navbar>,
    navbar_progress: Entity<NavbarProgressBar>,
    page_load_bar: Entity<PageLoadBar>,
    player: Entity<Player>,
    queue: Entity<QueuePane>,
    lyrics: Entity<LyricsPane>,
    views: HashMap<AppView, AnyView>,
    view_scroll: ScrollHandle,
    current_view: AppView,
    history: NavHistory,
    titlebar: Entity<Titlebar>,
}

impl MainWindow {
    pub fn current_view(&self) -> AppView {
        self.current_view
    }

    pub fn set_current_view(&mut self, view: AppView, window: &mut Window, cx: &mut Context<Self>) {
        let entry = NavEntry::capture(view, cx);
        let leaving = cx.global::<PageScroll>().offset();
        if self.history.push(entry.clone(), leaving) {
            let fresh = entry.starts_at_top().then(|| px(0.0));
            self.apply_entry(entry, fresh, window, cx);
        }
        if view == AppView::Settings
            && cx
                .try_global::<Updater>()
                .is_some_and(|updater| updater.available().is_some())
            && let Some(settings) = self.views.get(&AppView::Settings)
            && let Result::Ok(settings) = settings.clone().downcast::<SettingsView>()
        {
            settings.update(cx, |settings, cx| settings.show_general(cx));
        }
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.library
            .update(cx, |library, cx| library.focus_search(window, cx));
    }

    pub fn open_search_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_current_view(AppView::CatalogSearch, window, cx);
        self.focus_search(window, cx);
    }

    pub fn open_general_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_current_view(AppView::Settings, window, cx);
        if let Some(settings) = self.views.get(&AppView::Settings)
            && let Result::Ok(settings) = settings.clone().downcast::<SettingsView>()
        {
            settings.update(cx, |settings, cx| settings.show_general(cx));
        }
    }

    pub fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let leaving = cx.global::<PageScroll>().offset();
        if let Some((entry, scroll)) = self.history.go_back(leaving) {
            self.apply_entry(entry, Some(scroll), window, cx);
        }
    }

    pub fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let leaving = cx.global::<PageScroll>().offset();
        if let Some((entry, scroll)) = self.history.go_forward(leaving) {
            self.apply_entry(entry, Some(scroll), window, cx);
        }
    }

    fn apply_entry(
        &mut self,
        entry: NavEntry,
        scroll: Option<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = entry.view;
        entry.restore(cx);
        cx.global::<PageScroll>().arrive(scroll);

        self.current_view = view;
        cx.set_global(self.history.state());
        self.view_scroll.set_offset(point(px(0.0), px(0.0)));
        if view == AppView::Settings {
            navbar::status().clear("telemetry.consent");
        }
        cx.update_global::<ActiveView, _>(|active, _cx| {
            active.0 = view;
        });
        if view != AppView::Settings {
            refresh_servers(cx);
        }
        window.refresh();
        cx.notify();
    }
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let variables = cx.global::<Variables>();

        let content: AnyElement = self
            .views
            .get(&self.current_view)
            .map(|view| view.clone().into_any_element())
            .unwrap_or_else(|| div().into_any_element());

        let side_panel = cx.try_global::<SidePanel>().copied().unwrap_or_default();
        let fit_width = matches!(
            self.current_view,
            AppView::Home
                | AppView::Albums
                | AppView::Artist
                | AppView::CatalogArtist
                | AppView::CatalogSearch
                | AppView::Artists
                | AppView::Genres
                | AppView::Playlists
        );

        let mut element = flex_col()
            .size_full()
            .min_h_0()
            .bg(variables.background)
            .image_cache(chrome_image_cache())
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _ev, window, cx| this.go_back(window, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _ev, window, cx| this.go_forward(window, cx)),
            );

        if titlebar_visible(window) {
            element = element.child(self.titlebar.clone());
        } else if cfg!(target_os = "macos") && !window.is_fullscreen() {
            element = element.relative().child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(84.0))
                    .h(macos_titlebar_height())
                    .flex()
                    .items_center()
                    .child(history_buttons(cx)),
            );
        }

        element = element.child(
            flex_col()
                .pt(content_top_padding(window, variables))
                .pr(px(variables.padding_16))
                .pb(px(variables.padding_16))
                .pl(px(variables.padding_16))
                .gap(px(variables.padding_16))
                .flex_1()
                .min_w_0()
                .min_h_0()
                .size_full()
                .child(
                    flex_row()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .size_full()
                        .gap(px(variables.padding_16))
                        .child(
                            div()
                                .id("library-container")
                                .w(px(300.0))
                                .flex_shrink_0()
                                .min_h_0()
                                .h_full()
                                .child(
                                    pane("library").title("Library").child(self.library.clone()),
                                ),
                        )
                        .child(
                            flex_col()
                                .flex_1()
                                .min_w_0()
                                .min_h_0()
                                .h_full()
                                .gap(px(variables.padding_16))
                                .child(
                                    div()
                                        .id("navbar-container")
                                        .h(px(48.0))
                                        .w_full()
                                        .flex_shrink_0()
                                        .relative()
                                        .child(
                                            pane("navbar")
                                                .title("Navbar")
                                                .child(self.navbar.clone()),
                                        )
                                        .child(self.navbar_progress.clone()),
                                )
                                .child({
                                    let mut row = div()
                                        .flex()
                                        .flex_row()
                                        .flex_1()
                                        .min_w_0()
                                        .min_h_0()
                                        .size_full()
                                        .gap(px(variables.padding_16))
                                        .child(
                                            div()
                                                .image_cache(view_image_cache(self.current_view))
                                                .id("current-view-container")
                                                .flex_1()
                                                .min_w_0()
                                                .min_h_0()
                                                .h_full()
                                                .child(
                                                    pane("current-view")
                                                        .title(self.current_view.title())
                                                        .child(
                                                            div()
                                                                .relative()
                                                                .size_full()
                                                                .min_w_0()
                                                                .min_h_0()
                                                                .child(cx.global::<ViewportWidth>().probe())
                                                                .child({
                                                                    let scroll = Rc::new(self.view_scroll.clone());
                                                                    canvas(
                                                                        |bounds, _, _| {
                                                                            set_vertical_pin(Some(bounds));
                                                                            bounds
                                                                        },
                                                                        move |bounds, _, window, cx| {
                                                                            modifier_wheel_horizontal(
                                                                                scroll.clone(),
                                                                                bounds,
                                                                                "current-view-hwheel".into(),
                                                                                window,
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )
                                                                    .absolute()
                                                                    .size_full()
                                                                })
                                                                .child(
                                                                    div()
                                                                        .id("current-view-scroll")
                                                                        .restrict_scroll_to_axis()
                                                                        .size_full()
                                                                        .min_w_0()
                                                                        .min_h_0()
                                                                        .flex()
                                                                        .overflow_x_scroll()
                                                                        .track_scroll(&self.view_scroll)
                                                                        .child(
                                                                            div()
                                                                                .relative()
                                                                                .flex()
                                                                                .flex_col()
                                                                                .h_full()
                                                                                .when(fit_width, |this| {
                                                                                    this.w_full().min_w_0().overflow_hidden()
                                                                                })
                                                                                .when(!fit_width, |this| {
                                                                                    this.flex_shrink_0().min_w_full()
                                                                                })
                                                                                .child(content),
                                                                        ),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .absolute()
                                                                        .top_0()
                                                                        .right_0()
                                                                        .bottom_0()
                                                                        .left_0()
                                                                        .child(
                                                                            Scrollbar::new(&self.view_scroll)
                                                                                .id("current-view-hscroll")
                                                                                .axis(ScrollbarAxis::Horizontal),
                                                                        ),
                                                                )
                                                                .child(
                                                                    canvas(
                                                                        |_, _, _| set_vertical_pin(None),
                                                                        |_, _, _, _| {},
                                                                    )
                                                                    .absolute()
                                                                    .size_0(),
                                                                )
                                                                .child(self.page_load_bar.clone()),
                                                        ),
                                                ),
                                        );
                                    let side: Option<(&'static str, &'static str, AnyView)> =
                                        match side_panel {
                                            SidePanel::Queue => Some((
                                                "queue",
                                                "Queue",
                                                self.queue.clone().into(),
                                            )),
                                            SidePanel::Lyrics => Some((
                                                "lyrics",
                                                "Lyrics",
                                                self.lyrics.clone().into(),
                                            )),
                                            SidePanel::Closed => None,
                                        };
                                    if let Some((id, title, content)) = side {
                                        row = row.child(
                                            div()
                                                .id(SharedString::from(format!("{id}-container")))
                                                .w(px(300.0))
                                                .flex_shrink_0()
                                                .min_h_0()
                                                .h_full()
                                                .child(pane(id).title(title).child(content)),
                                        );
                                    }
                                    row
                                }),
                        ),
                )
                .child(
                    div()
                        .id("player-container")
                        .h(px(100.0))
                        .flex_shrink_0()
                        .w_full()
                        .child(
                            pane("player")
                                .title("Player")
                                .child(self.player.clone())
                                .into_any_element(),
                        ),
                ),
        );

        if let Some(prompt) = crate::ui::apple_prompt::current(cx) {
            element = element.child(deferred(prompt).priority(2));
        }

        let text_styles = element.text_style();
        *text_styles = TextStyleRefinement {
            color: Some(Hsla::from(variables.text)),
            font_family: Some(SharedString::new("Feature Mono")),
            font_features: Some(FontFeatures::new([
                (FontFeatureTag::expect_valid(*b"liga"), 0),
                (FontFeatureTag::CALT, 0),
                (FontFeatureTag::expect_valid(*b"clig"), 0),
            ])),
            font_size: Some(AbsoluteLength::Pixels(px(14.0))),
            line_height: Some(DefiniteLength::Absolute(AbsoluteLength::Pixels(px(14.0)))),
            ..Default::default()
        };

        element
    }
}

pub fn find_fonts(cx: &mut App) -> Result<()> {
    let assets = VleerAssetSource::new();
    let paths = assets.list("!bundled:fonts")?;
    let mut fonts = vec![];
    for path in paths {
        if (path.ends_with(".ttf") || path.ends_with(".otf"))
            && let Some(v) = assets.load(&path)?
        {
            fonts.push(v);
        }
    }

    let results = cx.text_system().add_fonts(fonts);
    debug!("loaded fonts: {:?}", cx.text_system().all_font_names());
    results
}

pub async fn run() -> Result<()> {
    let data_dir = dirs::data_dir()
        .expect("couldn't get data directory")
        .join("vleer");

    let config_dir = dirs::config_dir()
        .expect("couldn't get config directory")
        .join("vleer");

    let db_path = data_dir.join("library.db");
    let database = Database::new(&db_path)?;

    application()
        .with_assets(VleerAssetSource::new())
        .run(move |cx| {
            let (background_ui_tx, mut background_ui_rx) = futures::channel::mpsc::unbounded();

            cx.set_global(database);
            cx.set_global(Search::default());
            cx.set_global(ActiveView::default());
            cx.set_global(SelectedAlbum::default());
            cx.set_global(SelectedArtist::default());
            cx.set_global(SelectedPlaylist::default());
            cx.set_global(SelectedSource::default());
            cx.set_global(SelectedCatalog::default());
            cx.set_global(PageScroll::default());
            cx.set_global(NavState::default());
            cx.set_global(BackgroundUiNotifier::new(background_ui_tx));
            cx.set_global(PinnedItemsChanged);
            cx.set_global(LibraryDataChanged);
            cx.set_global(HomeDataChanged);
            cx.set_global(SidePanel::default());
            cx.set_global(ViewportWidth::default());
            cx.set_global(QueueChanged);
            cx.set_global(ServersChanged);

            let is_first_launch = Telemetry::is_first_launch(&data_dir);

            let executor = Executor::new();
            cx.set_global(executor.clone());

            cx.set_global(Config::load(&config_dir).expect("failed to initialize settings"));
            let db = cx.global::<Database>().clone();
            let config = cx.global::<Config>().clone();
            let notifier = cx.try_global::<BackgroundUiNotifier>().cloned();
            let queue = Queue::new(db.clone());
            cx.set_global(queue.clone());
            cx.observe_global::<QueueChanged>(|cx| cx.update_global::<Queue, _>(|_, _| {}))
                .detach();
            let playback = Playback::new(
                db.clone(),
                config.clone(),
                queue.clone(),
                executor.clone(),
                notifier.clone(),
            )
            .expect("failed to initialize playback context");
            cx.set_global(playback.clone());
            DiscordPresence::start(
                executor.clone(),
                db.clone(),
                config.clone(),
                queue.clone(),
                playback.clone(),
            );
            Variables::init(cx);
            cx.set_global(Telemetry::new(executor.clone(), data_dir.clone()));
            cx.set_global(LastfmClient::new());
            cx.set_global(LastfmAuthStatus::default());
            cx.set_global(ListenbrainzClient::new());
            cx.set_global(ListenbrainzStatus::default());
            cx.set_global(LrclibClient::new());
            LastfmScrobbler::start(
                executor.clone(),
                db.clone(),
                config.clone(),
                (queue.clone(), playback.clone()),
                cx.global::<LastfmClient>().clone(),
                cx.global::<ListenbrainzClient>().clone(),
            );
            Updater::init(cx, navbar::status());
            let controller =
                MediaController::new(Playback::command_sender(), db.clone(), executor.clone());
            playback.set_media_controls(Arc::new(controller.clone()));
            controller.start_monitor(playback.clone(), queue.clone());
            cx.set_global(controller);
            playback.start_monitor();
            tray::init(cx);

            if let Some(warning) = cx.global::<Config>().parse_warning() {
                navbar::status().set(
                    "config.parse_error",
                    warning,
                    None,
                    crate::status::StatusColor::Destructive,
                );
            }
            if is_first_launch {
                navbar::status().set(
                    "telemetry.consent",
                    "Enable telemetry in Settings: only OS, app version & song count →",
                    None,
                    crate::status::StatusColor::Accent,
                );
            }

            cx.spawn(async move |cx: &mut AsyncApp| {
                loop {
                    cx.update(|cx| {
                        let config = cx.global::<Config>().get().updates.clone();
                        let updater = cx.global::<Updater>().clone();
                        let idle = matches!(
                            updater.status(),
                            UpdateStatus::Idle | UpdateStatus::UpToDate | UpdateStatus::Failed(_)
                        );
                        if config.auto_check && idle && !crate::updater::is_managed_externally() {
                            crate::updater::run_check_in_background(
                                updater,
                                config.channel,
                                cx.background_executor(),
                            );
                        }
                    });
                    cx.background_executor().timer(UPDATE_CHECK_INTERVAL).await;
                }
            })
            .detach();

            find_fonts(cx)
                .inspect_err(|e| error!(?e, "Failed to load fonts"))
                .ok();
            cx.set_cursor_hide_mode(CursorHideMode::Never);
            register_actions(cx);
            bind_input_keys(cx);
            crate::ui::apple_prompt::init(cx);

            cx.spawn(async move |cx: &mut AsyncApp| {
                while let Some(event) = background_ui_rx.next().await {
                    cx.update(|cx| match event {
                        BackgroundUiEvent::HomeDataChanged => {
                            cx.set_global(HomeDataChanged);
                        }
                        BackgroundUiEvent::LibraryDataChanged => {
                            cx.set_global(LibraryDataChanged);
                        }
                        BackgroundUiEvent::CoversChanged => {
                            cx.set_global(CoversChanged);
                        }
                        BackgroundUiEvent::ServerConfigChanged => {
                            crate::ui::core_glue::save_server_config(cx);
                        }
                        BackgroundUiEvent::ServersChanged => {
                            cx.set_global(ServersChanged);
                        }
                        BackgroundUiEvent::QueueChanged => {
                            cx.set_global(QueueChanged);
                        }
                        BackgroundUiEvent::SongsReplaced(change) => {
                            if let Some(queue) = cx.try_global::<Queue>() {
                                queue.replace_songs(&change.remapped, &change.deleted);
                            }
                            if let Some(playback) = cx.try_global::<Playback>() {
                                playback.replace_current_song(&change.remapped);
                            }
                            cx.set_global(QueueChanged);
                        }
                        BackgroundUiEvent::DownloadFinished => {
                            if let Some(playback) = cx.try_global::<Playback>() {
                                playback.adopt_download();
                            }
                        }
                        BackgroundUiEvent::LoudnessChanged => {
                            if let Some(playback) = cx.try_global::<Playback>() {
                                playback.refresh_normalization();
                            }
                        }
                    });
                }
            })
            .detach();

            crate::ui::assets::image_cache::init(cx);
            cx.observe_global::<crate::ui::views::ActiveView>(|_| {
                crate::data::images::priority::clear_visible();
            })
            .detach();
            open_main_window(cx);

            crate::ui::core_glue::load_server_config(cx);
            let scanner =
                Scanner::from_config(cx.global::<Config>(), executor.clone(), notifier.clone());
            cx.set_global(scanner.clone());
            crate::ui::core_glue::watch_library_paths(cx);
            scanner.start(cx.global::<Config>(), &db, cx.global::<Telemetry>());
            let sync = SyncManager::new(executor.clone(), notifier.clone(), db.clone());
            cx.global::<Playback>().set_sync_manager(sync.clone());
            cx.set_global(sync);
            crate::ui::core_glue::match_apple_library(cx);
            crate::data::streaming::sweep_cache();
            let download_setting = cx.global::<Config>().get().servers.download.clone();
            cx.set_global(crate::data::downloads::DownloadManager::new(
                executor,
                notifier,
                db,
                download_setting,
            ));
            trim_heap_periodically(cx);
        });

    Ok(())
}

fn refresh_servers(cx: &App) {
    if let Some(sync) = cx.try_global::<SyncManager>() {
        sync.refresh(cx.global::<Database>().clone());
    }
}

pub fn open_main_window(cx: &mut App) {
    cx.set_quit_mode(QuitMode::Default);

    let throttle_inactive = cx.global::<Config>().get().appearance.throttle_inactive;

    let window = cx.open_window(
        WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some(SharedString::new("Vleer")),
                appears_transparent: true,
                traffic_light_position: traffic_light_position(),
            }),
            app_id: Some("vleer".to_string()),
            kind: WindowKind::Normal,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1280.0), px(720.0)),
                cx,
            ))),
            window_min_size: Some(Size::new(px(754.0), px(443.0))),
            inactive_frame_interval: if throttle_inactive {
                Some(std::time::Duration::from_micros(33_333))
            } else {
                None
            },
            ..Default::default()
        },
        |window, cx| {
            window.set_window_title("Vleer");
            window.on_window_should_close(cx, |_window, cx| {
                tray::prepare_close(cx);
                true
            });

            #[cfg(target_os = "windows")]
            if let Some(mc) = cx.try_global::<MediaController>() {
                mc.set_window_handle(window);
            }

            cx.new(|cx| {
                let library_entity = cx.new(Library::new);
                let navbar_entity = cx.new(Navbar::new);
                let navbar_progress_entity = cx.new(NavbarProgressBar::new);
                let page_load_bar = cx.new(PageLoadBar::new);
                let player_entity = cx.new(Player::new);
                let queue_entity = cx.new(QueuePane::new);
                let lyrics_entity = cx.new(LyricsPane::new);

                let views = ViewRegistry::register_all(window, cx);

                cx.observe_window_activation(window, |_, window, cx| {
                    if window.is_window_active() {
                        refresh_servers(cx);
                    }
                })
                .detach();

                MainWindow {
                    library: library_entity,
                    navbar: navbar_entity,
                    navbar_progress: navbar_progress_entity,
                    page_load_bar,
                    player: player_entity,
                    queue: queue_entity,
                    lyrics: lyrics_entity,
                    views,
                    view_scroll: ScrollHandle::new(),
                    current_view: AppView::Home,
                    history: NavHistory::new(AppView::Home),
                    titlebar: cx.new(Titlebar::new),
                }
            })
        },
    );
    cx.spawn(async move |_| {
        window.await.expect("failed to open main window");
    })
    .detach();

    cx.activate(true);
}
