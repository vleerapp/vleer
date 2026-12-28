use crate::data::db::Database;
use crate::data::models::{Cuid, ItemKind, PinnedItem};
use crate::media::playback::Playback;
use crate::media::queue::Queue;
use crate::ui::assets::image_cache::vleer_cache;
use crate::ui::assets::{ImageRequest, cover_uri, remote_cover_uri};
use crate::ui::components::context_menu::{
    ContextMenu, PinnedItemsChanged, QueueChanged, album_context_menu_items,
    artist_context_menu_items, catalog_context_menu_items, playlist_context_menu_items,
    song_context_menu_items,
};
use crate::ui::components::context_menu::{CoversChanged, LibraryDataChanged};
use crate::ui::components::div::flex_row;
use crate::ui::components::icons::icon;
use crate::ui::components::scrollbar::ScrollableElement;
use crate::ui::core_glue::play_catalog_item;
use crate::ui::{
    app::MainWindow,
    components::{
        button::Button,
        cover::cover,
        div::flex_col,
        icons,
        input::{InputEvent, TextInput},
        nav::{open_album, open_artist, open_catalog},
        nav_button::NavButton,
    },
    variables::Variables,
    views::{ActiveView, AppView, SelectedPlaylist},
};
use gpui::prelude::FluentBuilder;
use gpui::*;
use tracing::error;

const SEARCH_RESULT_LIMIT: i64 = 20;

#[derive(Default)]
pub struct Search {
    pub query: SharedString,

    pub reveal: bool,

    pub browsing: bool,
}

impl Global for Search {}

pub struct Library {
    search_input: Entity<TextInput>,
    pinned_items: Vec<PinnedItem>,
    search_results: Vec<PinnedItem>,
    search_counts: (usize, usize, usize, usize, usize),
    search_pending: bool,
    last_query: String,
    _search_task: Option<Task<()>>,

    context_menu: Entity<ContextMenu>,
}

fn reload_pinned_items(cx: &mut Context<Library>) {
    let db = cx.global::<Database>().clone();
    let bg = cx.background_executor().clone();
    cx.spawn(async move |this, cx: &mut AsyncApp| {
        let items = bg.spawn(async move { db.get_pinned() }).await;
        cx.update(|cx| {
            this.update(cx, |lib, cx| {
                lib.pinned_items = items;
                cx.notify();
            })
        })
        .ok();
    })
    .detach();
}

impl Library {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| TextInput::new(cx, "Search").with_icon(icons::SEARCH));

        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let items = bg.spawn(async move { db.get_pinned() }).await;

            cx.update(|cx| {
                this.update(cx, |lib, cx| {
                    lib.pinned_items = items;
                    cx.notify();
                })
            })
            .ok();
        })
        .detach();

        cx.subscribe(&search_input, |_, _, event: &InputEvent, cx| {
            let (query, submitted) = match event {
                InputEvent::Change(text) => (text.trim().to_string(), false),
                InputEvent::Submit(text) => (text.trim().to_string(), true),
                InputEvent::Blur => return,
            };
            let empty = query.is_empty();
            let apple = cx.global::<Database>().apple_tag().is_some();
            let view = cx.global::<ActiveView>().0;
            let filters = matches!(
                view,
                AppView::Songs
                    | AppView::Albums
                    | AppView::Artists
                    | AppView::Genres
                    | AppView::Playlists
                    | AppView::MissingSongs
            );
            let open = apple && !empty && view != AppView::CatalogSearch && (submitted || !filters);
            let browsing = cx.global::<Search>().browsing;
            let leave = apple && empty && !browsing && view == AppView::CatalogSearch;
            cx.update_global::<Search, _>(|s, _| {
                s.query = query.into();
                s.reveal = !empty && (s.reveal || open);
                s.browsing &= !open;
            });
            if leave
                && let Some(window) = cx.active_window().or_else(|| cx.windows().first().copied())
            {
                cx.defer(move |cx| {
                    window
                        .update(cx, |_, window, cx| {
                            if let Some(Some(root)) = window.root::<MainWindow>() {
                                root.update(cx, |main, cx| main.go_back(window, cx));
                            }
                        })
                        .ok();
                });
            }
        })
        .detach();

        cx.observe_global::<Search>(|this, cx| {
            let query = cx.global::<Search>().query.trim().to_string();

            if query == this.last_query {
                return;
            }
            this.last_query = query.clone();

            if query.is_empty() {
                this.search_results.clear();
                this.search_counts = (0, 0, 0, 0, 0);
                this.search_pending = false;
                this._search_task = None;
                cx.notify();
                return;
            }

            this.start_search(query, true, cx);
        })
        .detach();

        cx.observe_global::<PinnedItemsChanged>(|_, cx| {
            reload_pinned_items(cx);
        })
        .detach();

        cx.observe_global::<LibraryDataChanged>(|this, cx| {
            this.refresh(cx);
        })
        .detach();

        cx.observe_global::<CoversChanged>(|this, cx| this.refresh(cx))
            .detach();

        Self {
            search_input,
            pinned_items: Vec::new(),
            search_results: Vec::new(),
            search_counts: (0, 0, 0, 0, 0),
            search_pending: false,
            last_query: String::new(),
            _search_task: None,
            context_menu: cx.new(|_| ContextMenu::new()),
        }
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        cx.update_global::<Search, _>(|search, _| search.browsing = true);
        let focus = self.search_input.focus_handle(cx);
        window.defer(cx, move |window, cx| window.focus(&focus, cx));
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        reload_pinned_items(cx);
        if !self.last_query.is_empty() {
            let query = self.last_query.clone();
            self.start_search(query, false, cx);
        }
    }

    fn start_search(&mut self, query: String, show_pending: bool, cx: &mut Context<Self>) {
        if show_pending {
            self.search_pending = true;
        }
        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();
        self._search_task = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
            let (results, counts) = bg
                .spawn(async move {
                    let r = db.search(&query, SEARCH_RESULT_LIMIT);
                    let counts = db.count_search_matches(&query);
                    (r, counts)
                })
                .await;

            let mapped_results = match results {
                Ok(r) => r.into_iter().map(PinnedItem::from).collect::<Vec<_>>(),
                Err(e) => {
                    error!("library search failed: {}", e);
                    return;
                }
            };
            let counts = match counts {
                Ok(c) => c,
                Err(e) => {
                    error!("library search counts failed: {}", e);
                    return;
                }
            };

            cx.update(|cx| {
                this.update(cx, |lib, cx| {
                    lib.search_results = mapped_results;
                    lib.search_counts = counts;
                    lib.search_pending = false;
                    cx.notify();
                })
            })
            .ok();
        }));
    }
}

fn result_row(is_artist: bool, variables: &Variables) -> Div {
    flex_row()
        .bg(variables.element)
        .hover(|s| s.bg(variables.element_hover))
        .gap(px(variables.padding_8))
        .pr(px(variables.padding_8))
        .when(is_artist, |this| {
            this.rounded_tl(px(18.0)).rounded_bl(px(18.0))
        })
}

fn result_name(name: String) -> Div {
    div()
        .min_w_0()
        .overflow_x_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .font_weight(FontWeight(500.0))
        .child(name)
}

fn pinned_catalog_item(
    id: String,
    name: String,
    artwork: Option<String>,
    kind: ItemKind,
    variables: &Variables,
    context_menu: Entity<ContextMenu>,
) -> impl IntoElement {
    let is_artist = kind == ItemKind::Artist;
    let open_id = id.clone();
    let menu_id = id.clone();
    let play_id = id;

    result_row(is_artist, variables)
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |_event, window, cx| {
            let Some(item) = cx.global::<Database>().catalog_pin(kind, &open_id) else {
                return;
            };
            if item.is_station() {
                play_catalog_item(item, cx);
            } else {
                open_catalog(item, window, cx);
            }
        })
        .on_mouse_down(MouseButton::Right, move |event, _window, cx| {
            let Some(item) = cx.global::<Database>().catalog_pin(kind, &menu_id) else {
                return;
            };
            let items = catalog_context_menu_items(item, cx);
            context_menu.update(cx, |menu, cx| {
                menu.show(event.position, items, cx);
            });
        })
        .child(cover(
            36.0,
            artwork.as_deref().and_then(remote_cover_uri),
            is_artist,
            variables,
            (!is_artist).then_some(move |_window: &mut Window, cx: &mut App| {
                if let Some(item) = cx.global::<Database>().catalog_pin(kind, &play_id) {
                    play_catalog_item(item, cx);
                }
            }),
        ))
        .child(result_name(name))
}

fn pinned_item(
    id: Cuid,
    name: String,
    image_id: Option<String>,
    item_type: String,
    variables: &Variables,
    context_menu: Entity<ContextMenu>,
) -> impl IntoElement {
    let is_artist = item_type == "Artist";
    let is_album = item_type == "Album";
    let is_playlist = item_type == "Playlist";
    let item_type_clone = item_type.clone();
    let item_type_for_ctx = item_type.clone();
    let id_clone = id.clone();
    let id_for_ctx = id.clone();

    let uri = match (image_id.as_deref(), item_type.as_str()) {
        (Some(id), _) => Some(format!("!image://{id}")),
        (None, "Song") => Some(cover_uri(None, ImageRequest::Track(id.clone()))),
        (None, "Album") => Some(cover_uri(None, ImageRequest::Album(id.clone()))),
        (None, _) => None,
    };

    result_row(is_artist, variables)
        .when(is_artist, |div| {
            let artist_id = id.clone();
            div.cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_event, window, cx| {
                    open_artist(artist_id.clone(), window, cx);
                })
        })
        .when(is_album, |div| {
            let album_id = id.clone();
            div.cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_event, window, cx| {
                    open_album(album_id.clone(), window, cx);
                })
        })
        .when(is_playlist, |div| {
            let playlist_id = id.clone();
            div.cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_event, window, cx| {
                    cx.update_global::<SelectedPlaylist, _>(|sel, _| {
                        sel.id = Some(playlist_id.clone());
                        sel.focus_title = false;
                    });
                    if let Some(Some(root)) = window.root::<MainWindow>() {
                        root.update(cx, |view, cx| {
                            view.set_current_view(AppView::Playlist, window, cx);
                        });
                    }
                })
        })
        .on_mouse_down(MouseButton::Right, move |event, _window, cx| {
            let items = match item_type_for_ctx.as_str() {
                "Song" => song_context_menu_items(id_for_ctx.clone(), cx),
                "Album" => album_context_menu_items(id_for_ctx.clone(), cx),
                "Artist" => artist_context_menu_items(id_for_ctx.clone(), cx),
                "Playlist" => playlist_context_menu_items(id_for_ctx.clone(), cx),
                _ => vec![],
            };
            context_menu.update(cx, |menu, cx| {
                menu.show(event.position, items, cx);
            });
        })
        .child(cover(
            36.0,
            uri,
            is_artist,
            variables,
            (!is_artist).then_some(move |_window: &mut Window, cx: &mut App| {
                let item_type = item_type_clone.clone();
                let id = id_clone.clone();
                let db = cx.global::<Database>().clone();
                let bg = cx.background_executor().clone();

                cx.spawn(async move |cx: &mut AsyncApp| {
                    let song_ids = bg
                        .spawn(async move {
                            match item_type.as_str() {
                                "Album" => Ok::<Vec<Cuid>, anyhow::Error>(
                                    db.get_album_songs(&id)?.into_iter().map(|s| s.id).collect(),
                                ),
                                "Playlist" => Ok::<Vec<Cuid>, anyhow::Error>(
                                    db.get_playlist_songs(&id)?
                                        .into_iter()
                                        .map(|pt| pt.song.id)
                                        .collect(),
                                ),
                                "Song" => Ok::<Vec<Cuid>, anyhow::Error>(vec![id]),
                                _ => Ok::<Vec<Cuid>, anyhow::Error>(Vec::new()),
                            }
                        })
                        .await
                        .unwrap_or_else(|e| {
                            error!("pinned item songs query failed: {}", e);
                            Vec::new()
                        });

                    if !song_ids.is_empty() {
                        cx.update(|cx| {
                            cx.update_global::<Queue, _>(|queue, _| {
                                queue.clear();
                                queue.add_songs(song_ids);
                            });

                            cx.update_global::<Playback, _>(|playback, _cx| {
                                playback.play_queue();
                            });

                            cx.set_global(QueueChanged);
                        })
                    }
                })
                .detach();
            }),
        ))
        .child(result_name(name))
}

impl Render for Library {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let variables = cx.global::<Variables>();
        let search = cx.global::<Search>();
        let query = search.query.trim().to_string();
        let is_searching = !query.is_empty();

        let (s_count, al_count, ar_count, g_count, p_count) = if is_searching {
            self.search_counts
        } else {
            (0, 0, 0, 0, 0)
        };

        let displayed_items: Vec<PinnedItem> = if is_searching {
            let song_names: std::collections::HashSet<String> = self
                .search_results
                .iter()
                .filter(|i| i.item_type == "Song")
                .map(|i| i.name.to_lowercase())
                .collect();
            self.search_results
                .iter()
                .filter(|i| {
                    !(i.item_type == "Album" && song_names.contains(&i.name.to_lowercase()))
                })
                .cloned()
                .collect()
        } else {
            self.pinned_items.clone()
        };

        let has_display = !displayed_items.is_empty();
        let is_search_pending = is_searching && self.search_pending;
        let context_menu = self.context_menu.clone();

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .group("library")
            .child(div().absolute().size_0().child(context_menu.clone()))
            .child(
                flex_col()
                    .size_full()
                    .min_h_0()
                    .group_hover("library", |s| s.border_color(variables.accent))
                    .pl(px(variables.padding_16))
                    .pr(px(0.0))
                    .pt(px(variables.padding_16))
                    .pb(px(0.0))
                    .gap(px(variables.padding_16))
                    .child(
                        div()
                            .pr(px(variables.padding_16))
                            .child(self.search_input.clone()),
                    )
                    .child(
                        flex_col()
                            .id("links")
                            .pr(px(variables.padding_16))
                            .gap(px(variables.padding_16))
                            .flex_shrink_0()
                            .child(NavButton::new(
                                icons::SONGS,
                                Some("Songs"),
                                Some(s_count),
                                AppView::Songs,
                            ))
                            .child(NavButton::new(
                                icons::ALBUM,
                                Some("Albums"),
                                Some(al_count),
                                AppView::Albums,
                            ))
                            .child(NavButton::new(
                                icons::ARTIST,
                                Some("Artists"),
                                Some(ar_count),
                                AppView::Artists,
                            ))
                            .child(NavButton::new(
                                icons::GENRES,
                                Some("Genres"),
                                Some(g_count),
                                AppView::Genres,
                            ))
                            .child({
                                let is_active = window
                                    .root::<MainWindow>()
                                    .and_then(|r| {
                                        r.map(|r| r.read(cx).current_view() == AppView::Playlists)
                                    })
                                    .unwrap_or(false);
                                let (default_color, hover_color) = if is_active {
                                    (variables.text, variables.text)
                                } else {
                                    (variables.text_secondary, variables.text)
                                };
                                flex_row()
                                    .group("nav_btn_Playlists")
                                    .id("nav_btn_Playlists")
                                    .justify_between()
                                    .items_center()
                                    .cursor_pointer()
                                    .text_color(default_color)
                                    .group_hover("nav_btn_Playlists", |s| s.text_color(hover_color))
                                    .child(
                                        flex_row()
                                            .gap(px(variables.padding_8))
                                            .child(
                                                icon(icons::PLAYLIST)
                                                    .text_color(default_color)
                                                    .group_hover("nav_btn_Playlists", |s| {
                                                        s.text_color(hover_color)
                                                    }),
                                            )
                                            .child("Playlists"),
                                    )
                                    .child(
                                        flex_row()
                                            .gap(px(variables.padding_8))
                                            .items_center()
                                            .when(p_count != 0, |this| {
                                                this.child(p_count.to_string())
                                            })
                                            .child(
                                                Button::new("create-playlist-btn")
                                                    .icon(icons::PLUS)
                                                    .m(px(-8.0))
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        move |_event, window, cx| {
                                                            cx.stop_propagation();
                                                            let new_id = Cuid::new();
                                                            let db =
                                                                cx.global::<Database>().clone();
                                                            if let Err(e) = db.upsert_playlist(
                                                                &new_id, "", None, false,
                                                            ) {
                                                                error!(
                                                                    "Failed to create playlist: {}",
                                                                    e
                                                                );
                                                                return;
                                                            }
                                                            cx.update_global::<SelectedPlaylist, _>(
                                                                |sel, _| {
                                                                    sel.id = Some(new_id);
                                                                    sel.focus_title = true;
                                                                },
                                                            );
                                                            cx.set_global(LibraryDataChanged);
                                                            if let Some(Some(root)) =
                                                                window.root::<MainWindow>()
                                                            {
                                                                root.update(cx, |view, cx| {
                                                                    view.set_current_view(
                                                                        AppView::Playlist,
                                                                        window,
                                                                        cx,
                                                                    );
                                                                });
                                                            }
                                                        },
                                                    ),
                                            ),
                                    )
                                    .on_mouse_down(MouseButton::Left, move |_event, window, cx| {
                                        if let Some(Some(root)) = window.root::<MainWindow>() {
                                            root.update(cx, |view, cx| {
                                                view.set_current_view(
                                                    AppView::Playlists,
                                                    window,
                                                    cx,
                                                );
                                            });
                                        }
                                    })
                            }),
                    )
                    .when(has_display || is_searching, |this| {
                        this.child(
                            flex_col()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .child(
                                    div().pr(px(variables.padding_16)).child(
                                        div()
                                            .w_full()
                                            .h(px(1.0))
                                            .bg(variables.border)
                                            .flex_shrink_0(),
                                    ),
                                )
                                .child(if has_display {
                                    div()
                                        .flex_1()
                                        .min_h_0()
                                        .image_cache(vleer_cache("library-image-cache"))
                                        .overflow_y_scrollbar()
                                        .child(
                                            flex_col()
                                                .gap(px(variables.padding_8))
                                                .pr(px(variables.padding_16))
                                                .py(px(variables.padding_16))
                                                .children(displayed_items.iter().map(|item| {
                                                    let catalog = match item.item_type.as_str() {
                                                        "CatalogAlbum" => Some(ItemKind::Album),
                                                        "CatalogArtist" => Some(ItemKind::Artist),
                                                        "CatalogPlaylist" => {
                                                            Some(ItemKind::Playlist)
                                                        }
                                                        _ => None,
                                                    };
                                                    if let Some(kind) = catalog {
                                                        return pinned_catalog_item(
                                                            item.id.as_str().to_string(),
                                                            item.name.clone(),
                                                            item.image_id.clone(),
                                                            kind,
                                                            variables,
                                                            context_menu.clone(),
                                                        )
                                                        .into_any_element();
                                                    }
                                                    pinned_item(
                                                        item.id.clone(),
                                                        item.name.clone(),
                                                        item.image_id.clone(),
                                                        item.item_type.clone(),
                                                        variables,
                                                        context_menu.clone(),
                                                    )
                                                    .into_any_element()
                                                })),
                                        )
                                        .into_any_element()
                                } else if is_search_pending {
                                    div()
                                        .pt(px(variables.padding_16))
                                        .text_color(variables.text_secondary)
                                        .child("")
                                        .into_any_element()
                                } else {
                                    div()
                                        .pt(px(variables.padding_16))
                                        .text_color(variables.text_secondary)
                                        .child("No Results Found")
                                        .into_any_element()
                                }),
                        )
                    }),
            )
    }
}
