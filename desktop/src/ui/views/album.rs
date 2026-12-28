use crate::ui::components::scroller::SmoothScrollable;
use crate::ui::core_glue::{play_album_now, play_song_ids_now, play_song_ids_shuffled};
use crate::ui::views::artist::counted;
use gpui::{prelude::FluentBuilder, *};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use tracing::warn;

use crate::ui::assets::{ImageRequest, cover_uri, image_cache, remote_cover_uri};
use crate::{
    data::{
        catalog::{self, Item},
        db::Database,
        models::{Album, Cuid},
    },
    ui::{
        components::{
            button::Button,
            context_menu::{
                ContextMenu, LibraryDataChanged, album_context_menu_items,
                artist_context_menu_items,
            },
            cover::avatar,
            div::{flex_col, flex_row},
            icons::{self, source_suffix},
            nav::{open_artist, open_artist_named},
            progress_bar::PageLoad,
            scrollbar::{Scrollbar, ScrollbarAxis},
            song_table::{
                GetRowCountHandler, GetRowHandler, SongEntry, SongSorter, SongTable,
                SongTableEvent, is_playable, join_artists, queue_sorted_handler,
                song_entry_from_song,
            },
        },
        variables::Variables,
        views::{
            ActiveView, AppView, SelectedAlbum,
            catalog::{same_song_rows, track_entries},
        },
    },
};

type SongCache = Rc<RefCell<Vec<Arc<SongEntry>>>>;

type ArtistInfo = (Option<Cuid>, String, Option<String>);

#[derive(Clone)]
struct AppleAlbum {
    album_id: Cuid,
    source: SharedString,
    album: Item,
    tracks: Arc<Vec<Item>>,
}

pub struct AlbumView {
    album_id: Option<Cuid>,
    album: Option<Album>,
    artist_id: Option<Cuid>,
    artist_name: Option<String>,
    artist_image_id: Option<String>,
    artists_data: Vec<ArtistInfo>,
    year: Option<String>,
    genres: Vec<String>,
    total_duration_secs: i32,
    songs_cache: SongCache,
    load_task: Option<Task<()>>,
    table: Entity<SongTable>,
    context_menu: Entity<ContextMenu>,
    artists_scroll_handle: ScrollHandle,
    apple: Option<AppleAlbum>,
    apple_task: Option<Task<()>>,
    pictures_for: Option<Cuid>,
    pictures_task: Option<Task<()>>,
}

impl AlbumView {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let songs_cache: SongCache = Rc::new(RefCell::new(Vec::new()));

        let get_row_count: GetRowCountHandler = {
            let cache = songs_cache.clone();
            Rc::new(move |_cx, _sort| cache.borrow().len())
        };

        let sorter = SongSorter::new(songs_cache.clone());

        let get_row: GetRowHandler = {
            let sorter = sorter.clone();
            Rc::new(move |_cx, idx, sort| sorter.with_rows(sort, |rows| rows.get(idx).cloned()))
        };

        let table = SongTable::new(
            cx,
            get_row_count,
            get_row,
            Some(queue_sorted_handler(sorter)),
            None,
            true,
            false,
            false,
            false,
            px(0.0),
        );

        let mut view = Self {
            album_id: cx.global::<SelectedAlbum>().0.clone(),
            album: None,
            artist_id: None,
            artist_name: None,
            artist_image_id: None,
            artists_data: Vec::new(),
            year: None,
            genres: Vec::new(),
            total_duration_secs: 0,
            songs_cache,
            load_task: None,
            table,
            context_menu: cx.new(|_| ContextMenu::new()),
            artists_scroll_handle: ScrollHandle::new(),
            apple: None,
            apple_task: None,
            pictures_for: None,
            pictures_task: None,
        };

        if cx.global::<ActiveView>().0 == AppView::Album {
            view.reload(cx);
        }

        cx.observe_global::<SelectedAlbum>(|this, cx| {
            let new_id = cx.global::<SelectedAlbum>().0.clone();
            if new_id == this.album_id {
                return;
            }
            this.album_id = new_id;
            this.reload(cx);
        })
        .detach();

        cx.observe_global::<ActiveView>(|this, cx| {
            if cx.global::<ActiveView>().0 != AppView::Album {
                return;
            }
            let new_id = cx.global::<SelectedAlbum>().0.clone();
            if new_id != this.album_id || this.album.is_none() {
                this.album_id = new_id;
                this.reload(cx);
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
        let Some(album_id) = self.album_id.clone() else {
            self.album = None;
            self.artist_id = None;
            self.artist_name = None;
            self.artist_image_id = None;
            self.artists_data = Vec::new();
            self.year = None;
            self.genres = Vec::new();
            self.total_duration_secs = 0;
            self.songs_cache.borrow_mut().clear();
            let table = self.table.clone();
            cx.update_entity(&table, |_table, cx| cx.emit(SongTableEvent::NewRows));
            cx.notify();
            return;
        };

        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();
        let apple = self
            .apple
            .clone()
            .filter(|apple| apple.album_id == album_id);

        let task = cx.spawn(async move |this, cx: &mut AsyncApp| {
            let id_for = album_id.clone();
            let (
                album,
                artist_id,
                artist_name,
                artist_image_id,
                year,
                songs,
                artists_data,
                rows,
                total_ms,
            ) = bg
                .spawn(async move {
                    let album = db.get_album(&id_for).ok().flatten();
                    let songs = db.get_album_songs(&id_for).unwrap_or_default();
                    let primary_artist_name = album
                        .as_ref()
                        .and_then(|a| a.artists.first().cloned())
                        .or_else(|| songs.first().and_then(|s| s.artists.first().cloned()));
                    let artist = primary_artist_name
                        .as_deref()
                        .and_then(|name| db.get_artist_by_name(name).ok().flatten());
                    let artist_id = artist.as_ref().map(|a| a.id.clone());
                    let artist_image_id = artist.as_ref().and_then(|a| a.image_id.clone());
                    let artist_name = album
                        .as_ref()
                        .map(|a| {
                            if a.artists.is_empty() {
                                String::new()
                            } else {
                                join_artists(&a.artists).0
                            }
                        })
                        .filter(|s| !s.is_empty())
                        .or_else(|| {
                            songs
                                .first()
                                .map(|s| {
                                    if s.artists.is_empty() {
                                        String::new()
                                    } else {
                                        join_artists(&s.artists).0
                                    }
                                })
                                .filter(|s| !s.is_empty())
                        });
                    let artist_names_list: Vec<String> = album
                        .as_ref()
                        .map(|a| a.artists.clone())
                        .filter(|a| !a.is_empty())
                        .or_else(|| {
                            songs
                                .first()
                                .map(|s| s.artists.clone())
                                .filter(|a| !a.is_empty())
                        })
                        .unwrap_or_default();
                    let mut artists_data: Vec<ArtistInfo> = Vec::new();
                    for name in &artist_names_list {
                        let artist = db.get_artist_by_name(name).ok().flatten();
                        artists_data.push((
                            artist.as_ref().map(|a| a.id.clone()),
                            name.clone(),
                            artist.and_then(|a| a.image_id),
                        ));
                    }
                    let year = songs
                        .iter()
                        .find_map(|s| s.date.clone())
                        .map(|d| d.chars().take(4).collect::<String>())
                        .filter(|y| !y.is_empty());
                    let filled = apple.as_ref().and_then(|apple| {
                        catalog::fill_album(&db, &id_for, &apple.tracks)
                            .inspect_err(|e| warn!("could not fill the album: {e:#}"))
                            .ok()
                            .map(|tracks| (tracks, &apple.source))
                    });
                    let (rows, total_ms) = match filled {
                        Some((tracks, source)) => (
                            track_entries(&db, &tracks, source),
                            tracks.iter().map(catalog::Track::duration_ms).sum(),
                        ),
                        None => (
                            songs.iter().map(song_entry_from_song).collect(),
                            songs.iter().map(|s| i64::from(s.duration)).sum::<i64>(),
                        ),
                    };
                    (
                        album,
                        artist_id,
                        artist_name,
                        artist_image_id,
                        year,
                        songs,
                        artists_data,
                        rows,
                        total_ms,
                    )
                })
                .await;

            cx.update(|cx| {
                this.update(cx, |this, cx| {
                    if this.album_id.as_ref() != Some(&album_id) {
                        return;
                    }
                    this.album = album;
                    this.artist_id = artist_id;
                    this.artist_name = artist_name;
                    if artist_image_id.is_some() || this.artist_image_id.is_none() {
                        this.artist_image_id = artist_image_id;
                    }
                    this.artists_data = artists_data;
                    this.year = year;
                    this.total_duration_secs = i32::try_from(total_ms / 1000).unwrap_or(i32::MAX);
                    {
                        let mut seen = std::collections::BTreeSet::new();
                        for s in &songs {
                            for g in &s.genres {
                                seen.insert(g.clone());
                            }
                        }
                        this.genres = seen.into_iter().collect();
                    }
                    let rows_changed = { !same_song_rows(&this.songs_cache.borrow(), &rows) };
                    if rows_changed {
                        {
                            let mut cache = this.songs_cache.borrow_mut();
                            cache.clear();
                            cache.extend(rows);
                        }
                        let table = this.table.clone();
                        cx.update_entity(&table, |_t, cx| cx.emit(SongTableEvent::NewRows));
                    }
                    cx.notify();
                    if this.apple.as_ref().is_none_or(|a| a.album_id != album_id) {
                        this.load_apple(album_id.clone(), cx);
                    }
                    if this.pictures_for.as_ref() != Some(&album_id) {
                        this.load_pictures(album_id.clone(), cx);
                    }
                })
            })
            .ok();
        });

        self.load_task = Some(task);
    }

    fn load_pictures(&mut self, album_id: Cuid, cx: &mut Context<Self>) {
        let missing: Vec<Cuid> = self
            .artists_data
            .iter()
            .filter(|(_, _, image)| image.is_none())
            .filter_map(|(id, _, _)| id.clone())
            .collect();
        self.pictures_for = Some(album_id.clone());
        if missing.is_empty() {
            return;
        }
        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();
        self.pictures_task = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
            let filled = bg
                .spawn(async move { catalog::fill_artist_images(&db, &missing) })
                .await;

            cx.update(|cx| {
                this.update(cx, |this, cx| {
                    if this.album_id.as_ref() != Some(&album_id) {
                        return;
                    }
                    match filled {
                        Ok(true) => this.reload(cx),
                        Ok(false) => {}
                        Err(e) => warn!("could not load the artist pictures: {e:#}"),
                    }
                })
            })
            .ok();
        }));
    }

    fn load_apple(&mut self, album_id: Cuid, cx: &mut Context<Self>) {
        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();
        let loading = PageLoad::start(AppView::Album);
        self.apple_task = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
            let id = album_id.clone();
            let found = bg
                .spawn(async move {
                    let Some(server) = catalog::source(&db)? else {
                        return anyhow::Ok(None);
                    };
                    Ok(catalog::album_page(&db, &id)?.map(|page| (server.name, page)))
                })
                .await;
            drop(loading);

            cx.update(|cx| {
                this.update(cx, |this, cx| {
                    if this.album_id.as_ref() != Some(&album_id) {
                        return;
                    }
                    match found {
                        Ok(Some((source, (album, tracks)))) => {
                            if let Some(base) = album.artwork.as_deref().and_then(remote_cover_uri)
                            {
                                image_cache::preload_view_images(
                                    vec![format!("{base}?size=220")],
                                    cx,
                                );
                            }
                            this.apple = Some(AppleAlbum {
                                album_id,
                                source: source.into(),
                                album,
                                tracks: Arc::new(tracks),
                            });
                            this.reload(cx);
                        }
                        Ok(None) => {}
                        Err(e) => warn!("could not load the album from apple music: {e:#}"),
                    }
                })
            })
            .ok();
        }));
    }
}

pub(super) fn total_duration_string(total_secs: i32) -> String {
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;
    if hours > 0 {
        format!("{}h {}m", hours, minutes)
    } else {
        format!("{}m {}s", minutes, seconds)
    }
}

impl Render for AlbumView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let variables = *cx.global::<Variables>();
        let context_menu = self.context_menu.clone();

        let current_album = self
            .album
            .clone()
            .filter(|album| Some(&album.id) == self.album_id.as_ref());

        let body = if let Some(album) = current_album {
            let cover_size = 220.0_f32;
            let apple = self
                .apple
                .as_ref()
                .filter(|apple| apple.album_id == album.id)
                .map(|apple| &apple.album);
            let apple_cover = apple
                .and_then(|apple| apple.artwork.as_deref())
                .and_then(remote_cover_uri)
                .filter(|base| {
                    image_cache::view_images_loaded(
                        &[format!("{base}?size={}", cover_size as u32)],
                        cx,
                    )
                });
            let image: AnyElement = div()
                .id("album-cover")
                .size(px(cover_size))
                .bg(variables.border)
                .child(
                    img(format!(
                        "{}?size={}",
                        apple_cover.unwrap_or_else(|| cover_uri(
                            album.image_id.as_deref(),
                            ImageRequest::Album(album.id.clone())
                        )),
                        cover_size as u32
                    ))
                    .size(px(cover_size))
                    .object_fit(ObjectFit::Cover),
                )
                .into_any_element();

            let song_count = self.songs_cache.borrow().len();
            let duration = total_duration_string(self.total_duration_secs);
            let year = apple
                .and_then(Item::year)
                .map(str::to_string)
                .or_else(|| self.year.clone());
            let missing = self
                .songs_cache
                .borrow()
                .iter()
                .filter(|entry| entry.remote_only.is_some())
                .count();
            let album_id_play = album.id.clone();
            let album_id_menu = album.id.clone();
            let menu_for_button = context_menu.clone();
            let songs_for_shuffle = self.songs_cache.clone();
            let songs_for_play = self.songs_cache.clone();
            let _artist_id = self.artist_id.clone();

            let genres = apple
                .map(|apple| &apple.genres)
                .filter(|genres| !genres.is_empty())
                .unwrap_or(&self.genres);
            let genres_str = if genres.is_empty() {
                String::new()
            } else {
                format!(" \u{00B7} {}", genres.join(", "))
            };
            let db = cx.global::<Database>();
            let origin = db.album_origin(&album.id);
            let meta_line = match year {
                Some(y) => format!(
                    "{} \u{00B7} {} \u{00B7} {}{}",
                    y,
                    counted(song_count, "song"),
                    duration,
                    genres_str
                ),
                None => format!(
                    "{} \u{00B7} {}{}",
                    counted(song_count, "song"),
                    duration,
                    genres_str
                ),
            };
            let meta_line = if missing > 0 {
                format!("{meta_line} \u{00B7} {missing} not in your library")
            } else {
                meta_line
            };

            let header = flex_col()
                .w(px(0.0))
                .min_w_full()
                .flex_shrink_0()
                .gap(px(variables.padding_8))
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(18.0))
                        .line_height(px(22.0))
                        .text_ellipsis()
                        .overflow_x_hidden()
                        .w_full()
                        .min_w_0()
                        .child(album.title.clone()),
                )
                .child(
                    flex_row()
                        .gap(px(variables.padding_8))
                        .items_center()
                        .child(
                            div()
                                .min_w_0()
                                .whitespace_nowrap()
                                .overflow_x_hidden()
                                .text_ellipsis()
                                .text_color(variables.text_secondary)
                                .child(meta_line),
                        )
                        .children(source_suffix("album-source", &origin, &variables)),
                )
                .child(
                    flex_row()
                        .gap(px(variables.padding_8))
                        .pt(px(variables.padding_8))
                        .child(
                            Button::new("album-play-button")
                                .icon(icons::PLAY)
                                .items_center()
                                .gap(px(variables.padding_8))
                                .bg_color(variables.accent)
                                .color(variables.background)
                                .hover_color(variables.background)
                                .hover(|s| s.bg(variables.accent_hover))
                                .on_click(move |_event, _window, cx| {
                                    let rows = songs_for_play.borrow();

                                    if rows
                                        .iter()
                                        .any(|e| e.remote_only.is_some() && is_playable(e))
                                    {
                                        let song_ids = rows
                                            .iter()
                                            .filter(|e| is_playable(e))
                                            .map(|e| e.id.clone())
                                            .collect();
                                        drop(rows);
                                        play_song_ids_now(song_ids, cx);
                                    } else {
                                        drop(rows);
                                        play_album_now(album_id_play.clone(), cx);
                                    }
                                }),
                        )
                        .child(
                            Button::new("album-shuffle-button")
                                .icon(icons::SHUFFLE)
                                .items_center()
                                .gap(px(variables.padding_8))
                                .on_click(move |_event, _window, cx| {
                                    let song_ids: Vec<Cuid> = songs_for_shuffle
                                        .borrow()
                                        .iter()
                                        .filter(|e| is_playable(e))
                                        .map(|e| e.id.clone())
                                        .collect();
                                    play_song_ids_shuffled(song_ids, cx);
                                }),
                        )
                        .child(
                            Button::new("album-more-button")
                                .icon(icons::DOTS)
                                .items_center()
                                .gap(px(variables.padding_8))
                                .on_click(move |event, _window, cx| {
                                    let items = album_context_menu_items(album_id_menu.clone(), cx);
                                    menu_for_button.update(cx, |menu, cx| {
                                        menu.show(event.position(), items, cx);
                                    });
                                }),
                        ),
                );

            let artists_data = self.artists_data.clone();

            let menu_for_artists = context_menu.clone();
            let artists_list = flex_col().gap(px(variables.padding_16)).children(
                artists_data
                    .into_iter()
                    .enumerate()
                    .map(|(i, (artist_id, name, image_id))| {
                        let tile_id = format!("album-artist-{}", i);
                        let menu = menu_for_artists.clone();
                        flex_row()
                            .id(ElementId::Name(tile_id.clone().into()))
                            .gap(px(variables.padding_8))
                            .items_center()
                            .when(artist_id.is_none(), |this| {
                                let name = name.clone();
                                this.cursor_pointer()
                                    .hover(|s| s.text_color(variables.text_hover).underline())
                                    .on_click(move |_event, window, cx| {
                                        open_artist_named(&name, window, cx);
                                    })
                            })
                            .when_some(artist_id, |this, artist_id| {
                                let artist_id_menu = artist_id.clone();
                                this.cursor_pointer()
                                    .hover(|s| s.text_color(variables.text_hover).underline())
                                    .on_click(move |_event, window, cx| {
                                        open_artist(artist_id.clone(), window, cx);
                                    })
                                    .on_mouse_down(MouseButton::Right, move |event, _window, cx| {
                                        let items =
                                            artist_context_menu_items(artist_id_menu.clone(), cx);
                                        menu.update(cx, |menu, cx| {
                                            menu.show(event.position, items, cx);
                                        });
                                    })
                            })
                            .child(avatar(image_id.as_deref(), 36.0, &variables))
                            .child(
                                div()
                                    .id(ElementId::Name(format!("{}-name", tile_id).into()))
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .line_height(px(18.0))
                                    .child(name),
                            )
                            .into_any_element()
                    }),
            );

            let sidebar = flex_col()
                .w(px(cover_size))
                .h_full()
                .min_h_0()
                .flex_shrink_0()
                .child(image)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .mb(px(-variables.padding_24))
                        .relative()
                        .child(
                            flex_col()
                                .id("album-artists-scroll")
                                .size_full()
                                .overflow_y_scroll()
                                .track_scroll(&self.artists_scroll_handle)
                                .child(
                                    artists_list
                                        .flex_shrink_0()
                                        .pt(px(variables.padding_16))
                                        .pb(px(variables.padding_24)),
                                ),
                        )
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .right(px(-variables.padding_24))
                                .bottom_0()
                                .left_0()
                                .child(
                                    Scrollbar::new(&self.artists_scroll_handle)
                                        .axis(ScrollbarAxis::Vertical),
                                ),
                        )
                        .smooth_scroll(&self.artists_scroll_handle),
                );

            flex_row()
                .size_full()
                .p(px(variables.padding_24))
                .child(
                    flex_col()
                        .size_full()
                        .min_w_0()
                        .gap(px(variables.padding_16))
                        .child(header)
                        .child(self.table.clone()),
                )
                .gap(px(variables.padding_24))
                .items_start()
                .child(sidebar)
                .into_any_element()
        } else {
            flex_row()
                .id("album-loading")
                .w_full()
                .p(px(variables.padding_24))
                .text_color(variables.text_secondary)
                .child("Loading...")
                .into_any_element()
        };

        flex_col().size_full().child(
            div()
                .id("album-scroll-container")
                .flex_1()
                .size_full()
                .min_h_0()
                .relative()
                .child(div().id("album-content").size_full().child(body))
                .child(self.context_menu.clone()),
        )
    }
}
