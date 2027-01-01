use crate::data::catalog::{self, HELD_PREFIX, Item, Suggest};
use crate::data::config::Config;
use crate::data::db::Database;
use crate::data::downloads::DownloadManager;
use crate::data::models::{
    Album, Artist, Cuid, ItemKind, Origin, Playlist, PlaylistListItem, Song,
};
use crate::data::streaming::APPLE_PLAYABLE;
use crate::data::sync::SyncManager;
use crate::media::queue::Queue;
use crate::ui::app::MainWindow;
use crate::ui::assets::image_cache::vleer_cache;
use crate::ui::components::div::{flex_col, flex_row};
use crate::ui::components::icons::{self, icon};
use crate::ui::components::nav::{SongAlbum, open_artist, open_artist_named};
use crate::ui::components::scroller::SmoothScrollable;
use crate::ui::core_glue::{
    play_album_last, play_album_next, play_artist_now, play_playlist_last, play_playlist_next,
    queue_catalog_item,
};
use crate::ui::variables::Variables;
use crate::ui::views::{AppView, SelectedPlaylist};
use anyhow::Context as _;
use gpui::{prelude::*, *};
use std::rc::Rc;
use std::time::Duration;
use tracing::error;

#[derive(Default)]
pub struct PinnedItemsChanged;
impl Global for PinnedItemsChanged {}

#[derive(Default)]
pub struct LibraryDataChanged;
impl Global for LibraryDataChanged {}

#[derive(Default)]
pub struct HomeDataChanged;
impl Global for HomeDataChanged {}

#[derive(Default)]
pub struct CoversChanged;
impl Global for CoversChanged {}

#[derive(Default)]
pub struct ServersChanged;
impl Global for ServersChanged {}

pub use vleer_core::events::{BackgroundUiEvent, BackgroundUiNotifier, QueueChanged};

pub type MenuHandler = Rc<dyn Fn(&mut Window, &mut App) + 'static>;
pub type SubmenuAction = Rc<dyn Fn(Cuid, &mut App) + 'static>;

pub struct ContextMenuSubmenu {
    pub playlists: Vec<PlaylistListItem>,
    pub action: SubmenuAction,
}

pub struct ContextMenuItem {
    pub label: SharedString,
    pub icon: &'static str,
    pub handler: MenuHandler,
    pub disabled: bool,
    pub is_separator: bool,
    pub is_destructive: bool,
    pub submenu: Option<ContextMenuSubmenu>,
}

impl ContextMenuItem {
    pub fn entry(
        label: impl Into<SharedString>,
        icon_path: &'static str,
        handler: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            icon: icon_path,
            handler: Rc::new(handler),
            disabled: false,
            is_separator: false,
            is_destructive: false,
            submenu: None,
        }
    }

    pub fn destructive(
        label: impl Into<SharedString>,
        icon_path: &'static str,
        handler: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            icon: icon_path,
            handler: Rc::new(handler),
            disabled: false,
            is_separator: false,
            is_destructive: true,
            submenu: None,
        }
    }

    pub fn separator() -> Self {
        Self {
            label: "".into(),
            icon: "",
            handler: Rc::new(|_, _| {}),
            disabled: false,
            is_separator: true,
            is_destructive: false,
            submenu: None,
        }
    }

    pub fn with_submenu(
        label: impl Into<SharedString>,
        icon_path: &'static str,
        playlists: Vec<PlaylistListItem>,
        action: impl Fn(Cuid, &mut App) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            icon: icon_path,
            handler: Rc::new(|_, _| {}),
            disabled: false,
            is_separator: false,
            is_destructive: false,
            submenu: Some(ContextMenuSubmenu {
                playlists,
                action: Rc::new(action) as SubmenuAction,
            }),
        }
    }
}

pub struct ContextMenu {
    position: Option<Point<Pixels>>,
    items: Vec<ContextMenuItem>,
    active_submenu_idx: Option<usize>,
    submenu_panel_hovered: bool,
    submenu_close_generation: usize,
}

impl ContextMenu {
    pub fn new() -> Self {
        Self {
            position: None,
            items: Vec::new(),
            active_submenu_idx: None,
            submenu_panel_hovered: false,
            submenu_close_generation: 0,
        }
    }

    pub fn show(
        &mut self,
        position: Point<Pixels>,
        items: Vec<ContextMenuItem>,
        cx: &mut Context<Self>,
    ) {
        self.position = Some(position);
        self.items = items;
        self.active_submenu_idx = None;
        self.submenu_panel_hovered = false;
        self.submenu_close_generation = 0;
        cx.notify();
    }

    pub fn hide(&mut self, cx: &mut Context<Self>) {
        if self.position.is_some() {
            self.position = None;
            self.items.clear();
            self.active_submenu_idx = None;
            self.submenu_panel_hovered = false;
            self.submenu_close_generation = 0;
            cx.notify();
        }
    }
}

impl Render for ContextMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(position) = self.position else {
            return div().into_any_element();
        };

        let submenu_scroll = window
            .use_state(cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        let variables = *cx.global::<Variables>();
        let entity = cx.entity().downgrade();
        let entity_out = entity.clone();
        let active_sub_idx = self.active_submenu_idx;

        let menu_items: Vec<AnyElement> = self
            .items
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                if item.is_separator {
                    return div()
                        .id(ElementId::Name(format!("ctx-sep-{}", idx).into()))
                        .w_full()
                        .h(px(1.0))
                        .bg(variables.border)
                        .into_any_element();
                }

                let is_destructive = item.is_destructive;
                let is_disabled = item.disabled;
                let label = item.label.clone();
                let icon_path = item.icon;
                let handler = item.handler.clone();
                let has_submenu = item.submenu.is_some();
                let entity_item = entity.clone();
                let entity_hover = entity.clone();

                let text_color = if is_disabled {
                    variables.text_muted
                } else if is_destructive {
                    variables.destructive
                } else {
                    variables.text
                };

                flex_row()
                    .id(ElementId::Name(format!("ctx-item-{}", idx).into()))
                    .w_full()
                    .p(px(variables.padding_8))
                    .gap(px(variables.padding_8))
                    .items_center()
                    .text_color(text_color)
                    .when(active_sub_idx == Some(idx), |this| {
                        this.bg(variables.element_hover)
                    })
                    .when(!is_disabled, |this| {
                        this.cursor_pointer()
                            .hover(|s| s.bg(variables.element_hover))
                            .on_mouse_down(MouseButton::Left, move |_event, window, cx| {
                                if !has_submenu {
                                    handler(window, cx);
                                    entity_item
                                        .update(cx, |this, cx| {
                                            this.hide(cx);
                                        })
                                        .ok();
                                }
                            })
                    })
                    .on_hover(move |is_hovering: &bool, _, cx| {
                        let is_hovering = *is_hovering;
                        entity_hover
                            .update(cx, |this, cx| {
                                if is_hovering {
                                    this.submenu_close_generation =
                                        this.submenu_close_generation.wrapping_add(1);
                                    if has_submenu {
                                        this.active_submenu_idx = Some(idx);
                                    } else if !this.submenu_panel_hovered {
                                        this.active_submenu_idx = None;
                                    }
                                    cx.notify();
                                } else if has_submenu && this.active_submenu_idx == Some(idx) {
                                    let close_gen = this.submenu_close_generation.wrapping_add(1);
                                    this.submenu_close_generation = close_gen;
                                    let weak = cx.entity().downgrade();
                                    cx.spawn(async move |_this, cx: &mut AsyncApp| {
                                        let bg = cx.background_executor();
                                        bg.timer(Duration::from_millis(500)).await;
                                        cx.update(|cx| {
                                            weak.update(cx, |this, cx| {
                                                if this.submenu_close_generation == close_gen {
                                                    this.active_submenu_idx = None;
                                                    cx.notify();
                                                }
                                            })
                                            .ok();
                                        });
                                    })
                                    .detach();
                                }
                            })
                            .ok();
                    })
                    .child(icon(icon_path).text_color(if is_destructive {
                        variables.destructive
                    } else {
                        variables.text_secondary
                    }))
                    .child(div().flex_1().child(label))
                    .when(has_submenu, |this| {
                        this.child(
                            icon(icons::ARROW_RIGHT)
                                .text_color(variables.text_secondary)
                                .text_sm(),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        let submenu_element = if let Some(sub_idx) = self.active_submenu_idx {
            let sub_y = position.y
                + px(4.0)
                + px(self
                    .items
                    .iter()
                    .take(sub_idx)
                    .map(|i| if i.is_separator { 1.0f32 } else { 30.0f32 })
                    .sum::<f32>());
            if let Some(item) = self.items.get(sub_idx) {
                if let Some(submenu) = &item.submenu {
                    let sub_pos = point(position.x + px(249.0), sub_y);
                    let action = submenu.action.clone();
                    let entity_panel_hover = entity.clone();

                    let playlist_items: Vec<AnyElement> = submenu
                        .playlists
                        .iter()
                        .enumerate()
                        .map(|(pi, pl)| {
                            let pl_id = pl.id.clone();
                            let action = action.clone();
                            let entity_close = entity.clone();

                            let cover: AnyElement = if let Some(image_id) = &pl.image_id {
                                div()
                                    .size(px(32.0))
                                    .flex_shrink_0()
                                    .child(
                                        img(format!("!image://{}?size=32", image_id))
                                            .size_full()
                                            .object_fit(ObjectFit::Cover),
                                    )
                                    .into_any_element()
                            } else {
                                div()
                                    .size(px(32.0))
                                    .flex_shrink_0()
                                    .bg(variables.border)
                                    .into_any_element()
                            };

                            flex_row()
                                .id(ElementId::Name(format!("ctx-pl-item-{}", pi).into()))
                                .w_full()
                                .gap(px(variables.padding_8))
                                .items_center()
                                .cursor_pointer()
                                .text_color(variables.text)
                                .hover(|s| s.bg(variables.element_hover))
                                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                    action(pl_id.clone(), cx);
                                    entity_close
                                        .update(cx, |this, cx| {
                                            this.hide(cx);
                                        })
                                        .ok();
                                })
                                .child(cover)
                                .child(pl.name.clone())
                                .into_any_element()
                        })
                        .collect();

                    let create_btn = {
                        let entity_close = entity.clone();
                        flex_row()
                            .id("ctx-pl-create")
                            .w_full()
                            .p(px(variables.padding_8))
                            .gap(px(variables.padding_8))
                            .items_center()
                            .cursor_pointer()
                            .text_color(variables.text)
                            .hover(|s| s.bg(variables.element_hover))
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                let new_id = Cuid::new();
                                let db = cx.global::<Database>().clone();
                                if let Err(e) = db.upsert_playlist(&new_id, "", None, false) {
                                    error!("Failed to create playlist: {}", e);
                                    return;
                                }
                                cx.update_global::<SelectedPlaylist, _>(|sel, _| {
                                    sel.id = Some(new_id);
                                    sel.focus_title = true;
                                });
                                cx.set_global(LibraryDataChanged);
                                if let Some(Some(root)) = window.root::<MainWindow>() {
                                    root.update(cx, |view, cx| {
                                        view.set_current_view(AppView::Playlist, window, cx);
                                    });
                                }
                                entity_close
                                    .update(cx, |this, cx| {
                                        this.hide(cx);
                                    })
                                    .ok();
                            })
                            .child(
                                icon(icons::PLUS)
                                    .size(px(32.0))
                                    .text_color(variables.text_secondary),
                            )
                            .child("Create Playlist")
                    };

                    Some(
                        deferred(
                            anchored().position(sub_pos).child(
                                div()
                                    .image_cache(vleer_cache("ctx-submenu-image-cache"))
                                    .id("context-submenu-container")
                                    .occlude()
                                    .on_hover(move |is_hovering: &bool, _, cx| {
                                        entity_panel_hover
                                            .update(cx, |this, cx| {
                                                this.submenu_panel_hovered = *is_hovering;
                                                if *is_hovering {
                                                    this.submenu_close_generation = this
                                                        .submenu_close_generation
                                                        .wrapping_add(1);
                                                } else {
                                                    this.active_submenu_idx = None;
                                                }
                                                cx.notify();
                                            })
                                            .ok();
                                    })
                                    .w(px(250.0))
                                    .max_h(px(320.0))
                                    .overflow_y_scroll()
                                    .track_scroll(&submenu_scroll)
                                    .bg(variables.element)
                                    .border_1()
                                    .border_color(variables.border)
                                    .child(
                                        flex_col()
                                            .w_full()
                                            .children(playlist_items)
                                            .child(create_btn),
                                    )
                                    .smooth_scroll(&submenu_scroll),
                            ),
                        )
                        .priority(2),
                    )
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        let main_menu = deferred(
            anchored().position(position).child(
                div()
                    .id("context-menu-container")
                    .occlude()
                    .on_mouse_down_out(move |_event, _window, cx| {
                        entity_out
                            .update(cx, |this, cx| {
                                this.hide(cx);
                            })
                            .ok();
                    })
                    .w(px(250.0))
                    .bg(variables.element)
                    .border_1()
                    .border_color(variables.border)
                    .child(flex_col().w_full().children(menu_items)),
            ),
        )
        .priority(1);

        flex_row()
            .child(main_menu)
            .when_some(submenu_element, |d, sub| d.child(sub))
            .into_any_element()
    }
}

fn write_and_notify(cx: &mut App, write: impl FnOnce(&Database)) {
    let db = cx.global::<Database>().clone();
    write(&db);

    cx.set_global(LibraryDataChanged);
}

fn write_and_notify_pinned(cx: &mut App, write: impl FnOnce(&Database)) {
    let db = cx.global::<Database>().clone();
    write(&db);
    cx.set_global(LibraryDataChanged);
    cx.set_global(PinnedItemsChanged);
}

fn save_then(
    catalog_id: String,
    pins: bool,
    action: impl FnOnce(&Database, &Cuid) -> anyhow::Result<()> + Send + 'static,
    cx: &mut App,
) {
    let db = cx.global::<Database>().clone();
    let sync = cx.global::<SyncManager>().clone();
    let bg = cx.background_executor().clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let worker = db.clone();
        let saved = bg
            .spawn(async move {
                let server = catalog::source(&worker)?.context("the source was removed")?;
                let song_id = catalog::save_song(&worker, &server, &catalog_id)?;
                action(&worker, &song_id)?;
                anyhow::Ok(server.id)
            })
            .await;
        cx.update(|cx| match saved {
            Ok(server_id) => {
                cx.set_global(LibraryDataChanged);
                if pins {
                    cx.set_global(PinnedItemsChanged);
                }
                sync.sync_one(db, server_id);
            }
            Err(e) => sync.report_save_failure(&e),
        });
    })
    .detach();
}

fn go_to_items(db: &Database, song: Option<&Song>) -> Vec<ContextMenuItem> {
    let Some(song) = song else {
        return Vec::new();
    };
    let mut items = Vec::new();
    if let Some(name) = song.artists.first().filter(|name| !name.is_empty()) {
        let name = name.clone();
        items.push(ContextMenuItem::entry(
            "Go to artist",
            icons::ARTIST,
            move |window, cx| open_artist_named(&name, window, cx),
        ));
    }
    if let Some(album) = SongAlbum::of(db, &song.id, song.album_id.as_ref()) {
        items.push(ContextMenuItem::entry(
            "Go to album",
            icons::ALBUM,
            move |window, cx| album.clone().open(window, cx),
        ));
    }
    if !items.is_empty() {
        items.insert(0, ContextMenuItem::separator());
    }
    items
}

fn suggest_items(db: &Database, song_id: &Cuid) -> Vec<ContextMenuItem> {
    if !catalog::is_apple_song(db, song_id) {
        return Vec::new();
    }
    let current = catalog::suggested(song_id);
    let entries = [
        (
            Suggest::More,
            icons::ARROW_UP,
            "Suggest more",
            "Undo suggest more",
        ),
        (
            Suggest::Less,
            icons::ARROW_DOWN,
            "Suggest less",
            "Undo suggest less",
        ),
    ]
    .into_iter()
    .map(|(choice, icon, label, undo)| {
        let active = current == Some(choice);
        let wanted = (!active).then_some(choice);
        let song_id = song_id.clone();
        ContextMenuItem::entry(if active { undo } else { label }, icon, move |_, cx| {
            suggest(song_id.clone(), wanted, cx)
        })
    });
    std::iter::once(ContextMenuItem::separator())
        .chain(entries)
        .collect()
}

fn suggest(song_id: Cuid, wanted: Option<Suggest>, cx: &mut App) {
    let db = cx.global::<Database>().clone();
    let sync = cx.global::<SyncManager>().clone();
    cx.background_executor()
        .spawn(async move { sync.suggest(&db, &song_id, wanted) })
        .detach();
}

fn catalog_song_context_menu_items(
    held: &Cuid,
    catalog_id: &str,
    cx: &App,
) -> Vec<ContextMenuItem> {
    let db = cx.global::<Database>();
    let playlists = db.get_playlists("", 0, 1000).unwrap_or_default();
    let song = db.get_song(held).ok().flatten();

    let mut items = vec![
        ContextMenuItem::entry("Add to Library", icons::PLUS, {
            let id = catalog_id.to_string();
            move |_, cx| save_then(id.clone(), false, |_, _| Ok(()), cx)
        }),
        ContextMenuItem::separator(),
    ];
    if APPLE_PLAYABLE && song.is_some() {
        items.extend(queue_menu_items(held.clone()));
    }
    items.extend([
        ContextMenuItem::with_submenu("Add to Playlist", icons::PLAYLIST, playlists, {
            let id = catalog_id.to_string();
            move |playlist_id, cx| {
                save_then(
                    id.clone(),
                    false,
                    move |db, song_id| db.add_playlist_song(&playlist_id, song_id),
                    cx,
                )
            }
        }),
        ContextMenuItem::separator(),
        ContextMenuItem::entry("Favorite", icons::FAVORITE, {
            let id = catalog_id.to_string();
            move |_, cx| {
                save_then(
                    id.clone(),
                    false,
                    |db, song_id| db.set_favorite::<Song>(song_id, true),
                    cx,
                )
            }
        }),
        ContextMenuItem::entry("Pin", icons::PIN, {
            let id = catalog_id.to_string();
            move |_, cx| {
                save_then(
                    id.clone(),
                    true,
                    |db, song_id| db.set_pinned::<Song>(song_id, true),
                    cx,
                )
            }
        }),
    ]);
    items.extend(suggest_items(db, held));
    items.extend(go_to_items(db, song.as_ref()));
    items
}

pub fn catalog_context_menu_items(item: Item, cx: &App) -> Vec<ContextMenuItem> {
    let db = cx.global::<Database>();
    let pinned = db.catalog_pin(item.kind, &item.id).is_some();
    if !pinned && !item.is_station() {
        let owned = catalog::library_matches(db, std::slice::from_ref(&item))
            .ok()
            .and_then(|matches| matches.into_iter().next().flatten());
        if let Some(id) = owned {
            return match item.kind {
                ItemKind::Song => song_context_menu_items(id, cx),
                ItemKind::Album => album_context_menu_items(id, cx),
                ItemKind::Artist => artist_context_menu_items(id, cx),
                ItemKind::Playlist => playlist_context_menu_items(id, cx),
            };
        }
    }

    let mut items = Vec::new();
    let queueable = matches!(item.kind, ItemKind::Album | ItemKind::Playlist) && !item.is_station();
    if APPLE_PLAYABLE && queueable {
        for (label, icon, next) in [
            ("Play next", icons::PLAY_NEXT, true),
            ("Add to Queue", icons::PLAY_LAST, false),
        ] {
            let item = item.clone();
            items.push(ContextMenuItem::entry(label, icon, move |_, cx| {
                queue_catalog_item(item.clone(), next, cx)
            }));
        }
        items.push(ContextMenuItem::separator());
    }
    let (label, icon) = if pinned {
        ("Unpin", icons::UNPIN)
    } else {
        ("Pin", icons::PIN)
    };
    items.push(ContextMenuItem::entry(label, icon, {
        let item = item.clone();
        move |_, cx| {
            if let Err(e) = cx.global::<Database>().set_catalog_pinned(&item, !pinned) {
                error!("could not change the pin: {e}");
            }
            cx.set_global(PinnedItemsChanged);
        }
    }));
    if item.kind == ItemKind::Album && !item.artist.is_empty() {
        let name = item.artist.clone();
        items.push(ContextMenuItem::separator());
        items.push(ContextMenuItem::entry(
            "Go to artist",
            icons::ARTIST,
            move |window, cx| open_artist_named(&name, window, cx),
        ));
    }
    items
}

fn queue_menu_items(song_id: Cuid) -> [ContextMenuItem; 2] {
    [
        ContextMenuItem::entry("Play next", icons::PLAY_NEXT, {
            let id = song_id.clone();
            move |_, cx| {
                cx.update_global::<Queue, _>(|queue, _| {
                    queue.add_song_next(id.clone());
                });
                cx.set_global(QueueChanged);
            }
        }),
        ContextMenuItem::entry("Add to Queue", icons::PLAY_LAST, {
            let id = song_id;
            move |_, cx| {
                cx.update_global::<Queue, _>(|queue, _| {
                    queue.add_song(id.clone());
                });
                cx.set_global(QueueChanged);
            }
        }),
    ]
}

fn base_song_context_menu_items(song_id: Cuid, cx: &App) -> Vec<ContextMenuItem> {
    let db = cx.global::<Database>().clone();
    let song = db.get_song(&song_id).ok().flatten();
    let (favorite, pinned) = song
        .as_ref()
        .map_or((false, false), |song| (song.favorite, song.pinned));

    let fav_label = if favorite { "Unfavorite" } else { "Favorite" };
    let fav_icon = if favorite {
        icons::UNFAVORITE
    } else {
        icons::FAVORITE
    };
    let pin_label = if pinned { "Unpin" } else { "Pin" };
    let pin_icon = if pinned { icons::UNPIN } else { icons::PIN };

    let playlists = db.get_playlists("", 0, 1000).unwrap_or_default();

    let mut items = Vec::from(queue_menu_items(song_id.clone()));
    items.extend([
        ContextMenuItem::with_submenu("Add to Playlist", icons::PLAYLIST, playlists, {
            let song_id = song_id.clone();
            move |playlist_id, cx| {
                let db = cx.global::<Database>().clone();
                if let Err(e) = db.add_playlist_song(&playlist_id, &song_id) {
                    error!("append_song_to_playlist failed: {e}");
                }
                cx.set_global(LibraryDataChanged);
            }
        }),
        ContextMenuItem::separator(),
        ContextMenuItem::entry(fav_label, fav_icon, {
            let id = song_id.clone();
            move |_, cx| {
                let id = &id;
                write_and_notify(cx, move |db| {
                    if let Err(e) = db.set_favorite::<Song>(id, !favorite) {
                        error!("set_favorite song failed: {e}");
                    }
                });
            }
        }),
        ContextMenuItem::entry(pin_label, pin_icon, {
            let id = song_id.clone();
            move |_, cx| {
                let id = &id;
                write_and_notify_pinned(cx, move |db| {
                    if let Err(e) = db.set_pinned::<Song>(id, !pinned) {
                        error!("set_pinned song failed: {e}");
                    }
                });
            }
        }),
    ]);
    if !favorite {
        items.extend(suggest_items(&db, &song_id));
    }
    items.extend(go_to_items(&db, song.as_ref()));
    items.extend([
        ContextMenuItem::separator(),
        ContextMenuItem::destructive("Remove from library", icons::TRASH, {
            let id = song_id.clone();
            move |_, cx| {
                let id = &id;
                write_and_notify(cx, move |db| {
                    if let Err(e) = db.delete_song(id) {
                        error!("remove_song failed: {e}");
                    }
                });
            }
        }),
    ]);
    items
}

pub fn song_in_playlist_context_menu_items(
    song_id: Cuid,
    entry_id: Cuid,
    cx: &App,
) -> Vec<ContextMenuItem> {
    let mut items = song_context_menu_items(song_id, cx);
    let remove = ContextMenuItem::entry("Remove from playlist", icons::X, move |_, cx| {
        let db = cx.global::<Database>().clone();
        if let Err(e) = db.delete_playlist_entry(&entry_id) {
            error!("remove_song_from_playlist failed: {e}");
        }
        cx.set_global(LibraryDataChanged);
    });
    let at = items
        .iter()
        .position(|item| item.is_destructive)
        .unwrap_or(items.len());
    items.insert(at, remove);
    items
}

fn base_album_context_menu_items(album_id: Cuid, cx: &App) -> Vec<ContextMenuItem> {
    let db = cx.global::<Database>().clone();
    let album = db.get_album(&album_id).ok().flatten();
    let artist_name = album.as_ref().and_then(|a| a.artists.first().cloned());
    let (favorite, pinned) = album
        .map(|a| (a.favorite, a.pinned))
        .unwrap_or((false, false));

    let fav_label = if favorite { "Unfavorite" } else { "Favorite" };
    let fav_icon = if favorite {
        icons::UNFAVORITE
    } else {
        icons::FAVORITE
    };
    let pin_label = if pinned { "Unpin" } else { "Pin" };
    let pin_icon = if pinned { icons::UNPIN } else { icons::PIN };

    let playlists = db.get_playlists("", 0, 1000).unwrap_or_default();

    vec![
        ContextMenuItem::entry("Play next", icons::PLAY_NEXT, {
            let id = album_id.clone();
            move |_, cx| play_album_next(id.clone(), cx)
        }),
        ContextMenuItem::entry("Add to Queue", icons::PLAY_LAST, {
            let id = album_id.clone();
            move |_, cx| play_album_last(id.clone(), cx)
        }),
        ContextMenuItem::with_submenu("Add to Playlist", icons::PLAYLIST, playlists, {
            let album_id = album_id.clone();
            move |playlist_id, cx| {
                let db = cx.global::<Database>().clone();
                if let Ok(songs) = db.get_album_songs(&album_id) {
                    for song in &songs {
                        if let Err(e) = db.add_playlist_song(&playlist_id, &song.id) {
                            error!("add_playlist_song failed: {e}");
                        }
                    }
                }
                cx.set_global(LibraryDataChanged);
            }
        }),
        ContextMenuItem::separator(),
        ContextMenuItem::entry(fav_label, fav_icon, {
            let id = album_id.clone();
            move |_, cx| {
                let id = &id;
                write_and_notify(cx, move |db| {
                    if let Err(e) = db.set_favorite::<Album>(id, !favorite) {
                        error!("set_favorite album failed: {e}");
                    }
                });
            }
        }),
        ContextMenuItem::entry(pin_label, pin_icon, {
            let id = album_id.clone();
            move |_, cx| {
                let id = &id;
                write_and_notify_pinned(cx, move |db| {
                    if let Err(e) = db.set_pinned::<Album>(id, !pinned) {
                        error!("set_pinned album failed: {e}");
                    }
                });
            }
        }),
        ContextMenuItem::separator(),
        ContextMenuItem::entry("Go to artist", icons::ARTIST, {
            let name = artist_name.clone();
            move |window, cx| {
                if let Some(name) = &name {
                    open_artist_named(name, window, cx);
                }
            }
        }),
        ContextMenuItem::separator(),
        ContextMenuItem::destructive("Remove from library", icons::TRASH, {
            move |_, cx| {
                let id = &album_id;
                write_and_notify(cx, move |db| {
                    if let Err(e) = db.delete_album(id) {
                        error!("remove album failed: {e}");
                    }
                });
            }
        }),
    ]
}

pub fn artist_context_menu_items(artist_id: Cuid, cx: &App) -> Vec<ContextMenuItem> {
    let db = cx.global::<Database>().clone();
    let artist = db.get_artist(&artist_id).ok().flatten();
    let favorite = artist.as_ref().map(|a| a.favorite).unwrap_or(false);
    let pinned = artist.as_ref().map(|a| a.pinned).unwrap_or(false);

    let fav_label = if favorite { "Unfavorite" } else { "Favorite" };
    let fav_icon = if favorite {
        icons::UNFAVORITE
    } else {
        icons::FAVORITE
    };
    let pin_label = if pinned { "Unpin" } else { "Pin" };
    let pin_icon = if pinned { icons::UNPIN } else { icons::PIN };

    vec![
        ContextMenuItem::entry("Play all songs", icons::PLAY, {
            let id = artist_id.clone();
            move |_, cx| play_artist_now(id.clone(), cx)
        }),
        ContextMenuItem::separator(),
        ContextMenuItem::entry(fav_label, fav_icon, {
            let id = artist_id.clone();
            move |_, cx| {
                let id = &id;
                write_and_notify(cx, move |db| {
                    if let Err(e) = db.set_favorite::<Artist>(id, !favorite) {
                        error!("set_favorite artist failed: {e}");
                    }
                });
            }
        }),
        ContextMenuItem::entry(pin_label, pin_icon, {
            let artist_id = artist_id.clone();
            move |_, cx| {
                let id = &artist_id;
                write_and_notify_pinned(cx, move |db| {
                    if let Err(e) = db.set_pinned::<Artist>(id, !pinned) {
                        error!("set_pinned artist failed: {e}");
                    }
                });
            }
        }),
        ContextMenuItem::separator(),
        ContextMenuItem::entry("Go to albums", icons::ALBUM, {
            let id = artist_id.clone();
            move |window, cx| open_artist(id.clone(), window, cx)
        }),
    ]
}

fn base_playlist_context_menu_items(playlist_id: Cuid, cx: &App) -> Vec<ContextMenuItem> {
    let db = cx.global::<Database>().clone();
    let playlist = db.get_playlist(&playlist_id).ok().flatten();
    let pinned = playlist.map(|p| p.pinned).unwrap_or(false);

    let pin_label = if pinned { "Unpin" } else { "Pin" };
    let pin_icon = if pinned { icons::UNPIN } else { icons::PIN };

    vec![
        ContextMenuItem::entry("Play next", icons::PLAY_NEXT, {
            let id = playlist_id.clone();
            move |_, cx| play_playlist_next(id.clone(), cx)
        }),
        ContextMenuItem::entry("Add to Queue", icons::PLAY_LAST, {
            let id = playlist_id.clone();
            move |_, cx| play_playlist_last(id.clone(), cx)
        }),
        ContextMenuItem::separator(),
        ContextMenuItem::entry(pin_label, pin_icon, {
            let id = playlist_id.clone();
            move |_, cx| {
                let id = &id;
                write_and_notify_pinned(cx, move |db| {
                    if let Err(e) = db.set_pinned::<Playlist>(id, !pinned) {
                        error!("set_pinned playlist failed: {e}");
                    }
                });
            }
        }),
        ContextMenuItem::separator(),
        ContextMenuItem::entry("Clear playlist", icons::ERASER, {
            let id = playlist_id.clone();
            move |_, cx| {
                let id = &id;
                write_and_notify(cx, move |db| {
                    if let Err(e) = db.clear_playlist(id) {
                        error!("clear_playlist failed: {e}");
                    }
                });
            }
        }),
        ContextMenuItem::separator(),
        ContextMenuItem::destructive("Delete playlist", icons::TRASH, {
            move |window, cx| {
                let id = &playlist_id;
                write_and_notify(cx, move |db| {
                    if let Err(e) = db.delete_playlist(id) {
                        error!("delete_playlist failed: {e}");
                    }
                });
                let is_viewing = cx.global::<SelectedPlaylist>().id.as_ref() == Some(&playlist_id);
                if is_viewing {
                    cx.update_global::<SelectedPlaylist, _>(|sel, _| sel.id = None);
                    if let Some(Some(root)) = window.root::<MainWindow>() {
                        root.update(cx, |view, cx| {
                            view.set_current_view(AppView::Playlists, window, cx);
                        });
                    }
                }
            }
        }),
    ]
}

fn download_items(
    origin: &Origin,
    downloadable: usize,
    songs: Vec<Cuid>,
    noun: &str,
    pending: usize,
) -> (Vec<ContextMenuItem>, Option<ContextMenuItem>) {
    let mut items = Vec::new();
    let mut remove = None;
    if downloadable > pending {
        let ids = songs.clone();
        items.push(ContextMenuItem::entry(
            if origin.songs == 1 {
                "Download".to_string()
            } else {
                format!("Download {noun}")
            },
            icons::DOWNLOAD,
            move |_, cx| {
                let db = cx.global::<Database>().clone();
                let setting = cx.global::<Config>().get().servers.download.clone();
                cx.global::<DownloadManager>()
                    .clone()
                    .request(db, ids.clone(), setting);
            },
        ));
    }
    if origin.downloaded > 0 || pending > 0 {
        remove = Some(ContextMenuItem::destructive(
            match (origin.downloaded > 0, origin.songs == 1) {
                (true, true) => "Remove download",
                (true, false) => "Remove downloads",
                (false, true) => "Cancel download",
                (false, false) => "Cancel downloads",
            }
            .to_string(),
            icons::DOWNLOAD_OFF,
            move |_, cx| {
                let db = cx.global::<Database>().clone();
                cx.global::<DownloadManager>().clone().remove(&db, &songs);
                cx.set_global(LibraryDataChanged);
            },
        ));
    }
    (items, remove)
}

fn with_downloads(
    mut items: Vec<ContextMenuItem>,
    origin: Origin,
    songs: Vec<Cuid>,
    noun: &str,
    db: &Database,
) -> Vec<ContextMenuItem> {
    let pending = db
        .pending_downloads()
        .unwrap_or_default()
        .iter()
        .filter(|download| songs.contains(&download.song_id))
        .count();
    let downloadable = db
        .downloadable_songs(&songs, APPLE_PLAYABLE)
        .unwrap_or_default()
        .len();
    let (extra, remove) = download_items(&origin, downloadable, songs, noun, pending);
    for (offset, item) in extra.into_iter().enumerate() {
        items.insert(offset, item);
    }
    if let Some(remove) = remove {
        match items.iter().position(|item| item.is_destructive) {
            Some(index) => items.insert(index, remove),
            None => {
                items.push(ContextMenuItem::separator());
                items.push(remove);
            }
        }
    }
    items
}

pub fn song_context_menu_items(song_id: Cuid, cx: &App) -> Vec<ContextMenuItem> {
    if let Some(catalog_id) = song_id.as_str().strip_prefix(HELD_PREFIX) {
        return catalog_song_context_menu_items(&song_id, catalog_id, cx);
    }
    let origin = cx.global::<Database>().song_origin(&song_id);
    with_downloads(
        base_song_context_menu_items(song_id.clone(), cx),
        origin,
        vec![song_id],
        "songs",
        cx.global::<Database>(),
    )
}

pub fn album_context_menu_items(album_id: Cuid, cx: &App) -> Vec<ContextMenuItem> {
    let db = cx.global::<Database>();
    let origin = db.album_origin(&album_id);
    let songs = db
        .get_album_songs(&album_id)
        .unwrap_or_default()
        .into_iter()
        .map(|song| song.id)
        .collect();
    with_downloads(
        base_album_context_menu_items(album_id, cx),
        origin,
        songs,
        "album",
        db,
    )
}

fn server_playlist_items(playlist_id: &Cuid, cx: &App) -> Vec<ContextMenuItem> {
    let db = cx.global::<Database>();
    let servers = db.get_servers().unwrap_or_default();
    if servers.is_empty() {
        return Vec::new();
    }
    let hosts = db.playlist_server_ids(playlist_id).unwrap_or_default();
    let mut items = vec![ContextMenuItem::separator()];
    for server in servers {
        let playlist_id = playlist_id.clone();
        if hosts.contains(&server.id) {
            items.push(ContextMenuItem::entry(
                format!("Unlink from {}", server.name),
                icons::UNLINK,
                move |_, cx| {
                    let (playlist_id, server_id) = (&playlist_id, &server.id);
                    write_and_notify(cx, move |db| {
                        if let Err(e) = db.stop_syncing_playlist(playlist_id, server_id) {
                            error!("stop_syncing_playlist failed: {e}");
                        }
                    });
                },
            ));
        } else {
            items.push(ContextMenuItem::entry(
                format!("Upload to {}", server.name),
                icons::UPLOAD,
                move |_, cx| {
                    let db = cx.global::<Database>().clone();
                    cx.global::<SyncManager>().clone().push_playlist(
                        db,
                        playlist_id.clone(),
                        server.id.clone(),
                    );
                },
            ));
        }
    }
    if items.len() == 1 {
        items.clear();
    }
    items
}

pub fn playlist_context_menu_items(playlist_id: Cuid, cx: &App) -> Vec<ContextMenuItem> {
    let db = cx.global::<Database>();
    let origin = db.playlist_origin(&playlist_id);
    let songs = db.playlist_songs_in_order(&playlist_id).unwrap_or_default();
    let server_items = server_playlist_items(&playlist_id, cx);
    let mut items = with_downloads(
        base_playlist_context_menu_items(playlist_id, cx),
        origin,
        songs,
        "songs",
        db,
    );
    let after_pin = items
        .iter()
        .position(|item| matches!(item.label.as_ref(), "Pin" | "Unpin"))
        .map_or(items.len(), |index| index + 1);
    for (offset, item) in server_items.into_iter().enumerate() {
        items.insert(after_pin + offset, item);
    }
    items
}
