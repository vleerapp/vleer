use crate::ui::core_glue::{play_artist_now, play_song_ids_now, play_song_ids_shuffled};
use gpui::{prelude::FluentBuilder, *};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use tracing::warn;

use crate::{
    data::{
        catalog::{self, ArtistPage, Item},
        db::Database,
        models::{Artist, Cuid, ItemKind, Origin, Song, SourceBadge},
    },
    ui::{
        assets::{ImageRequest, cover_uri, image_cache, remote_cover_uri},
        components::{
            button::Button,
            card::dedupe_badges,
            context_menu::{
                ContextMenu, LibraryDataChanged, album_context_menu_items,
                artist_context_menu_items, catalog_context_menu_items,
            },
            cover::{cover, release_row},
            div::{flex_col, flex_row},
            icons::{self, source_suffix},
            nav::{open_album, open_catalog},
            progress_bar::PageLoad,
            scrollbar::ScrollableElement,
            song_table::{SongEntry, SongTableItem, song_entry_from_song},
        },
        core_glue::play_catalog_item,
        variables::Variables,
        views::{
            ActiveView, AppView, SelectedArtist,
            catalog::{
                badged_grid, catalog_item_badges, grid_columns, origin_badges, same_song_rows,
                section, song_list, song_rows, track_entries, track_items, with_apple_badge,
                with_song_badges,
            },
        },
    },
};

const HERO_HEIGHT: f32 = 280.0;
const HERO_IMAGE_SIZE: u32 = 64;
const HERO_BLUR_SIGMA: u32 = 8;
const AVATAR_SIZE: f32 = 160.0;

pub(super) fn counted(count: usize, noun: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{plural}")
}

struct Release {
    key: String,
    album_id: Option<Cuid>,
    title: String,
    image_id: Option<String>,
    year: Option<String>,
    songs: Vec<Song>,
    catalog: Option<Item>,
    badges: Vec<SourceBadge>,
}

impl Release {
    fn from_catalog((item, badges): (Item, Vec<SourceBadge>)) -> Self {
        Self {
            key: format!("apple:{}", item.id),
            album_id: None,
            title: item.title.clone(),
            image_id: None,
            year: item.year().map(str::to_string),
            songs: Vec::new(),
            catalog: Some(item),
            badges,
        }
    }

    fn cover(&self) -> Option<String> {
        if let Some(item) = &self.catalog {
            return item.artwork.as_deref().and_then(remote_cover_uri);
        }
        let fallback = match (&self.album_id, self.songs.first()) {
            (Some(album_id), _) => ImageRequest::Album(album_id.clone()),
            (None, Some(song)) => ImageRequest::Track(song.id.clone()),
            (None, None) => return None,
        };
        Some(cover_uri(self.image_id.as_deref(), fallback))
    }

    fn subtitle(&self) -> String {
        let count = match &self.catalog {
            Some(item) => item
                .track_count
                .map(|count| counted(count as usize, "song")),
            None => Some(counted(self.songs.len(), "song")),
        };
        [self.year.clone(), count]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" \u{00B7} ")
    }
}

struct ArtistData {
    artist: Option<Artist>,
    song_ids: Arc<Vec<Cuid>>,
    albums: Vec<Release>,
    appears_on: Vec<Release>,
    top_songs: Vec<Arc<SongEntry>>,
}

fn load_releases(db: &Database, artist_id: &Cuid, appears_on: bool) -> Vec<Release> {
    db.get_artist_albums(artist_id, appears_on)
        .unwrap_or_default()
        .into_iter()
        .map(|album| Release {
            key: album.id.to_string(),
            songs: db.get_album_songs(&album.id).unwrap_or_default(),
            badges: origin_badges(db, ItemKind::Album, &album.id),
            album_id: Some(album.id),
            title: album.title,
            image_id: album.image_id,
            year: album
                .year
                .map(|y| y.chars().take(4).collect::<String>())
                .filter(|y| !y.is_empty()),
            catalog: None,
        })
        .collect()
}

#[derive(Clone)]
struct ArtistApple {
    source: SharedString,
    page: Arc<ArtistPage>,
}

fn add_missing(db: &Database, artist_id: &Cuid, releases: &mut Vec<Release>, found: &[Item]) {
    let missing = catalog::missing_releases(db, artist_id, found).unwrap_or_else(|e| {
        warn!("could not compare with the library: {e:#}");
        Vec::new()
    });
    for release in releases.iter_mut().filter(|r| r.album_id.is_some()) {
        if found
            .iter()
            .any(|item| catalog::same_release(&item.title, &release.title))
        {
            release.badges = with_apple_badge(db, std::mem::take(&mut release.badges));
        }
    }
    let badges = catalog_item_badges(db, &missing);
    releases.extend(missing.into_iter().zip(badges).map(Release::from_catalog));
    releases.sort_by(|a, b| {
        (a.album_id.is_none() && a.catalog.is_none())
            .cmp(&(b.album_id.is_none() && b.catalog.is_none()))
            .then_with(|| b.year.cmp(&a.year))
    });
}

fn load_artist(db: &Database, artist_id: &Cuid, apple: Option<&ArtistApple>) -> ArtistData {
    let song_ids = db.get_artist_song_ids(artist_id).unwrap_or_default();
    let mut albums = load_releases(db, artist_id, false);

    let loose: Vec<Song> = db
        .get_songs_by_ids(&song_ids)
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.album_id.is_none())
        .collect();
    if !loose.is_empty() {
        albums.push(Release {
            key: "loose".to_string(),
            album_id: None,
            title: "Other Songs".to_string(),
            image_id: None,
            year: None,
            badges: dedupe_badges(
                loose
                    .iter()
                    .flat_map(|song| origin_badges(db, ItemKind::Song, &song.id))
                    .collect(),
            ),
            songs: loose,
            catalog: None,
        });
    }

    let mut appears_on = load_releases(db, artist_id, true);
    let mut top_songs = Vec::new();
    if let Some(apple) = apple {
        add_missing(db, artist_id, &mut albums, &apple.page.releases);
        add_missing(db, artist_id, &mut appears_on, &apple.page.appears_on);
        top_songs = song_rows(db, &apple.page.top_songs, &apple.source);
    }

    ArtistData {
        artist: db.get_artist(artist_id).ok().flatten(),
        song_ids: Arc::new(song_ids),
        albums,
        appears_on,
        top_songs,
    }
}

pub struct ArtistView {
    artist_id: Option<Cuid>,
    data: Option<ArtistData>,
    expanded: HashSet<String>,
    tracks: HashMap<String, Vec<Entity<SongTableItem>>>,
    track_entries: HashMap<String, Vec<Arc<SongEntry>>>,
    load_task: Option<Task<()>>,
    context_menu: Entity<ContextMenu>,
    apple: Option<ArtistApple>,
    apple_task: Option<Task<()>>,
    top_songs: Vec<Entity<SongTableItem>>,
    top_songs_cache: Vec<Arc<SongEntry>>,
    release_tracks: HashMap<String, (SharedString, Arc<Vec<Item>>)>,
    fill_tasks: HashMap<String, Task<()>>,
}

impl ArtistView {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            artist_id: cx.global::<SelectedArtist>().0.clone(),
            data: None,
            expanded: HashSet::new(),
            tracks: HashMap::new(),
            track_entries: HashMap::new(),
            load_task: None,
            context_menu: cx.new(|_| ContextMenu::new()),
            apple: None,
            apple_task: None,
            top_songs: Vec::new(),
            top_songs_cache: Vec::new(),
            release_tracks: HashMap::new(),
            fill_tasks: HashMap::new(),
        };

        if cx.global::<ActiveView>().0 == AppView::Artist {
            view.reload(cx);
            view.load_apple(cx);
        }

        cx.observe_global::<ActiveView>(|this, cx| {
            if cx.global::<ActiveView>().0 != AppView::Artist {
                return;
            }
            let new_id = cx.global::<SelectedArtist>().0.clone();
            if new_id != this.artist_id || this.data.is_none() {
                this.artist_id = new_id;
                this.data = None;
                this.expanded.clear();
                this.tracks.clear();
                this.track_entries.clear();
                this.top_songs.clear();
                this.top_songs_cache.clear();
                this.apple = None;
                this.release_tracks.clear();
                this.fill_tasks.clear();
                this.reload(cx);
                this.load_apple(cx);
            }
        })
        .detach();

        cx.observe_global::<LibraryDataChanged>(|this, cx| {
            this.reload(cx);
        })
        .detach();

        view
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(artist_id) = self.artist_id.clone() else {
            self.data = None;
            cx.notify();
            return;
        };

        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();
        let apple = self.apple.clone();

        self.load_task = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
            let id = artist_id.clone();
            let data = bg
                .spawn(async move { load_artist(&db, &id, apple.as_ref()) })
                .await;

            cx.update(|cx| {
                this.update(cx, |this, cx| {
                    if this.artist_id.as_ref() != Some(&artist_id) {
                        return;
                    }
                    if !same_song_rows(&this.top_songs_cache, &data.top_songs) {
                        this.top_songs = track_items(cx, data.top_songs.clone(), true);
                        this.top_songs_cache = data.top_songs.clone();
                    }
                    this.data = Some(data);
                    for key in this.expanded.clone() {
                        if !this.tracks.contains_key(&key) {
                            this.build_tracks(&key, cx);
                        }
                    }
                    cx.notify();
                })
            })
            .ok();
        }));
    }

    fn load_apple(&mut self, cx: &mut Context<Self>) {
        self.apple_task = None;
        let Some(artist_id) = self.artist_id.clone() else {
            return;
        };
        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();
        let loading = PageLoad::start(AppView::Artist);

        self.apple_task = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
            let id = artist_id.clone();
            let found = bg
                .spawn(async move {
                    let Some(server) = catalog::source(&db)? else {
                        return anyhow::Ok(None);
                    };
                    Ok(catalog::artist_page(&db, &id)?.map(|page| (server.name, page)))
                })
                .await;
            drop(loading);

            cx.update(|cx| {
                this.update(cx, |this, cx| {
                    if this.artist_id.as_ref() != Some(&artist_id) {
                        return;
                    }
                    match found {
                        Ok(Some((source, page))) => {
                            let mut preload: Vec<String> = page
                                .artwork
                                .as_deref()
                                .and_then(remote_cover_uri)
                                .map(|base| hero_remote_preload_uris(&base))
                                .unwrap_or_default();
                            for release in page.releases.iter().chain(&page.appears_on).take(24) {
                                if let Some(cover) =
                                    release.artwork.as_deref().and_then(remote_cover_uri)
                                {
                                    preload.push(format!("{cover}?size=64"));
                                }
                            }
                            image_cache::preload_view_images(preload, cx);
                            this.apple = Some(ArtistApple {
                                source: source.into(),
                                page: Arc::new(page),
                            });
                            this.reload(cx);
                        }
                        Ok(None) => {}
                        Err(e) => warn!("could not load the artist from apple music: {e:#}"),
                    }
                })
            })
            .ok();
        }));
    }

    fn release(&self, key: &str) -> Option<&Release> {
        self.data.as_ref().and_then(|data| {
            data.albums
                .iter()
                .chain(&data.appears_on)
                .find(|release| release.key == key)
        })
    }

    fn build_tracks(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(release) = self.release(key) else {
            return;
        };
        let album_id = release.album_id.clone();
        let item = release.catalog.clone();
        if item.is_none() {
            let rows = release.songs.iter().map(song_entry_from_song).collect();
            let items = track_items(cx, rows, false);
            self.tracks.insert(key.to_string(), items);
        }
        if album_id.is_none() && item.is_none() {
            return;
        }

        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();
        let cached = self.release_tracks.get(key).cloned();
        let key = key.to_string();
        let task_key = key.clone();
        let loading = cached.is_none().then(|| PageLoad::start(AppView::Artist));

        let task = cx.spawn(async move |this, cx: &mut AsyncApp| {
            let filled = bg
                .spawn(async move {
                    let Some(server) = catalog::source(&db)? else {
                        return anyhow::Ok(None);
                    };
                    let source = SharedString::from(server.name.clone());
                    let tracks = match (cached, &item, &album_id) {
                        (Some((_, tracks)), _, _) => tracks,
                        (None, Some(item), _) => {
                            Arc::new(catalog::request(&db, &server, |catalog| {
                                catalog.tracks(ItemKind::Album, &item.id)
                            })?)
                        }
                        (None, None, Some(album_id)) => match catalog::album_page(&db, album_id)? {
                            Some((_, tracks)) => Arc::new(tracks),
                            None => return Ok(None),
                        },
                        (None, None, None) => return Ok(None),
                    };
                    let rows = match &album_id {
                        Some(album_id) => track_entries(
                            &db,
                            &catalog::fill_album(&db, album_id, &tracks)?,
                            &source,
                        ),
                        None => song_rows(&db, &tracks, &source),
                    };
                    Ok(Some((source, tracks, rows)))
                })
                .await;
            drop(loading);

            cx.update(|cx| {
                this.update(cx, |this, cx| {
                    match filled {
                        Ok(Some((source, tracks, rows))) => {
                            this.release_tracks.insert(key.clone(), (source, tracks));
                            let items = track_items(cx, rows.clone(), false);
                            this.track_entries.insert(key.clone(), rows);
                            this.tracks.insert(key, items);
                        }
                        Ok(None) => {}
                        Err(e) => {
                            warn!("could not load the album from apple music: {e:#}");
                            if !this.tracks.contains_key(&key) {
                                this.expanded.remove(&key);
                            }
                        }
                    }
                    cx.notify();
                })
            })
            .ok();
        });
        self.fill_tasks.insert(task_key, task);
    }

    fn releases_section(
        &self,
        id: &str,
        title: &str,
        releases: &[Release],
        variables: &Variables,
        cx: &mut Context<Self>,
    ) -> Div {
        let db = cx.global::<Database>();
        let rows = releases.iter().map(|release| {
            let expanded = self.expanded.contains(&release.key);
            let release_ids: Rc<Vec<Cuid>> =
                Rc::new(release.songs.iter().map(|s| s.id.clone()).collect());

            let tracks = match self.tracks.get(&release.key) {
                _ if !expanded => Vec::new(),
                Some(items) => items
                    .iter()
                    .cloned()
                    .map(IntoElement::into_any_element)
                    .collect(),
                None => vec![
                    div()
                        .pb(px(variables.padding_16))
                        .text_color(variables.text_secondary)
                        .child("Loading...")
                        .into_any_element(),
                ],
            };

            let key = release.key.clone();
            let menu = self.context_menu.clone();
            let album_id = release.album_id.clone();
            let open_id = release.album_id.clone();
            let open_item = release.catalog.clone();
            let play_item = release.catalog.clone();
            let menu_item = release.catalog.clone();
            let opens = open_id.is_some() || open_item.is_some();
            let badges =
                with_song_badges(db, &release.badges, self.track_entries.get(&release.key));

            release_row(
                format!("{id}-{}", release.key),
                release.cover(),
                release.title.clone(),
                release.subtitle(),
                badges,
                expanded,
                variables,
                cx.listener(move |this, _event, _window, cx| {
                    if !this.expanded.remove(&key) {
                        this.expanded.insert(key.clone());
                        this.build_tracks(&key, cx);
                    }
                    cx.notify();
                }),
                move |_window, cx| match &play_item {
                    Some(item) => play_catalog_item(item.clone(), cx),
                    None => play_song_ids_now(release_ids.to_vec(), cx),
                },
                move |event, _window, cx| {
                    let items = match (&album_id, &menu_item) {
                        (Some(album_id), _) => album_context_menu_items(album_id.clone(), cx),
                        (None, Some(item)) => catalog_context_menu_items(item.clone(), cx),
                        (None, None) => return,
                    };
                    menu.update(cx, |menu, cx| menu.show(event.position, items, cx));
                },
                opens.then_some(move |window: &mut Window, cx: &mut App| {
                    match (&open_id, &open_item) {
                        (Some(id), _) => open_album(id.clone(), window, cx),
                        (None, Some(item)) => open_catalog(item.clone(), window, cx),
                        (None, None) => {}
                    }
                }),
                tracks,
            )
        });

        section(
            title,
            flex_col()
                .w_full()
                .gap(px(variables.padding_16))
                .children(rows),
            variables,
        )
    }
}

fn hero_remote_preload_uris(base_uri: &str) -> Vec<String> {
    vec![
        format!("{base_uri}?size={}", AVATAR_SIZE as u32),
        format!("{base_uri}?size={HERO_IMAGE_SIZE}&blur={HERO_BLUR_SIGMA}"),
    ]
}

pub(super) fn hero(
    name: String,
    image_uri: Option<String>,
    stats: String,
    origin: &Origin,
    buttons: impl IntoElement,
    variables: &Variables,
) -> impl IntoElement {
    let solid = Hsla::from(variables.background);

    div()
        .id("artist-hero")
        .relative()
        .w_full()
        .h(px(HERO_HEIGHT))
        .flex_shrink_0()
        .overflow_hidden()
        .bg(variables.element)
        .when_some(image_uri.clone(), |this, uri| {
            this.child(
                img(format!(
                    "{uri}?size={HERO_IMAGE_SIZE}&blur={HERO_BLUR_SIGMA}"
                ))
                .absolute()
                .size_full()
                .object_fit(ObjectFit::Cover),
            )
        })
        .child(div().absolute().size_full().bg(linear_gradient(
            180.0,
            linear_color_stop(solid.opacity(0.35), 0.0),
            linear_color_stop(solid, 1.0),
        )))
        .child(
            flex_row()
                .absolute()
                .size_full()
                .items_end()
                .p(px(variables.padding_24))
                .pb(px(variables.padding_16))
                .gap(px(variables.padding_24))
                .child(cover(
                    AVATAR_SIZE,
                    image_uri,
                    true,
                    variables,
                    None::<fn(&mut Window, &mut App)>,
                ))
                .child(
                    flex_col()
                        .min_w_0()
                        .gap(px(variables.padding_8))
                        .child(
                            div()
                                .text_size(px(40.0))
                                .line_height(px(44.0))
                                .font_weight(FontWeight::BOLD)
                                .overflow_x_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(name),
                        )
                        .child(
                            flex_row()
                                .gap(px(variables.padding_8))
                                .min_w_0()
                                .items_center()
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_color(variables.text_secondary)
                                        .whitespace_nowrap()
                                        .overflow_x_hidden()
                                        .text_ellipsis()
                                        .child(stats),
                                )
                                .children(source_suffix("artist-source", origin, variables)),
                        )
                        .child(buttons),
                ),
        )
}

impl Render for ArtistView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let variables = *cx.global::<Variables>();
        let context_menu = self.context_menu.clone();
        let columns = grid_columns(window, cx);
        let similar = self
            .apple
            .as_ref()
            .map(|apple| apple.page.similar.clone())
            .unwrap_or_default();
        let artwork = self
            .apple
            .as_ref()
            .and_then(|apple| apple.page.artwork.as_deref())
            .and_then(remote_cover_uri)
            .filter(|base| image_cache::view_images_loaded(&hero_remote_preload_uris(base), cx));

        let status = |text: &'static str| {
            flex_row()
                .id("artist-status")
                .w_full()
                .p(px(variables.padding_24))
                .text_color(variables.text_secondary)
                .child(text)
                .into_any_element()
        };

        let body = match self.data.as_ref().map(|d| (d, d.artist.as_ref())) {
            None => status("Loading..."),
            Some((_, None)) => status("Artist not found"),
            Some((data, Some(artist))) => {
                let owned = data.albums.iter().filter(|r| r.album_id.is_some());
                let stats = format!(
                    "{} \u{00B7} {}",
                    counted(data.song_ids.len(), "song"),
                    counted(owned.count(), "album")
                );

                let db = cx.global::<Database>();
                let origin = db.artist_origin(&artist.id);
                let artist_id_play = artist.id.clone();
                let artist_id_menu = artist.id.clone();
                let ids_shuffle = data.song_ids.clone();
                let menu_for_button = context_menu.clone();

                let buttons = flex_row()
                    .gap(px(variables.padding_8))
                    .pt(px(variables.padding_8))
                    .child(
                        Button::new("artist-play-button")
                            .icon(icons::PLAY)
                            .items_center()
                            .gap(px(variables.padding_8))
                            .bg_color(variables.accent)
                            .color(variables.background)
                            .hover_color(variables.background)
                            .hover(|s| s.bg(variables.accent_hover))
                            .on_click(move |_event, _window, cx| {
                                play_artist_now(artist_id_play.clone(), cx);
                            }),
                    )
                    .child(
                        Button::new("artist-shuffle-button")
                            .icon(icons::SHUFFLE)
                            .items_center()
                            .gap(px(variables.padding_8))
                            .on_click(move |_event, _window, cx| {
                                play_song_ids_shuffled(ids_shuffle.to_vec(), cx);
                            }),
                    )
                    .child(
                        Button::new("artist-more-button")
                            .icon(icons::DOTS)
                            .items_center()
                            .gap(px(variables.padding_8))
                            .on_click(move |event, _window, cx| {
                                let items = artist_context_menu_items(artist_id_menu.clone(), cx);
                                menu_for_button.update(cx, |menu, cx| {
                                    menu.show(event.position(), items, cx);
                                });
                            }),
                    );

                flex_col()
                    .w_full()
                    .child(hero(
                        artist.name.clone(),
                        artwork.or_else(|| {
                            artist.image_id.as_ref().map(|id| format!("!image://{id}"))
                        }),
                        stats,
                        &origin,
                        buttons,
                        &variables,
                    ))
                    .child(
                        flex_col()
                            .w_full()
                            .p(px(variables.padding_24))
                            .pt(px(0.0))
                            .gap(px(variables.padding_24))
                            .when(!self.top_songs.is_empty(), |this| {
                                this.child(section(
                                    "Top Songs",
                                    song_list(Some(&self.top_songs)),
                                    &variables,
                                ))
                            })
                            .when(!data.albums.is_empty(), |this| {
                                this.child(self.releases_section(
                                    "artist-albums",
                                    "Discography",
                                    &data.albums,
                                    &variables,
                                    cx,
                                ))
                            })
                            .when(!data.appears_on.is_empty(), |this| {
                                this.child(self.releases_section(
                                    "artist-appears-on",
                                    "Appears On",
                                    &data.appears_on,
                                    &variables,
                                    cx,
                                ))
                            })
                            .when(!similar.is_empty(), |this| {
                                this.child(badged_grid(
                                    "Similar Artists",
                                    "artist-similar",
                                    &similar,
                                    columns,
                                    1,
                                    &self.context_menu,
                                    &variables,
                                    cx,
                                ))
                            }),
                    )
                    .into_any_element()
            }
        };

        div()
            .id("artist-container")
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .id("artist-scroll-container")
                    .flex_1()
                    .size_full()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .page()
                    .child(body)
                    .child(self.context_menu.clone()),
            )
    }
}
