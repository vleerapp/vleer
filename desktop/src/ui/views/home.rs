use crate::ui::assets::{ImageRequest, remote_cover_uri};
use crate::ui::core_glue::{play_album_now, play_catalog_item, play_song_now};
use crate::{
    data::{
        catalog::{self, Item, Shelf},
        db::Database,
        models::{Cuid, ItemKind, RecentItem, Server, SourceBadge},
    },
    ui::{
        components::{
            button::Button,
            card::{
                CARD_GRID_GAP, Card, CardImageShape, card_columns, card_spacer, content_width,
                lift_apple_badge,
            },
            context_menu::{
                ContextMenu, HomeDataChanged, LibraryDataChanged, ServersChanged,
                album_context_menu_items, catalog_context_menu_items, song_context_menu_items,
            },
            div::{flex_col, flex_row},
            icons,
            nav::{open_album, open_catalog},
            progress_bar::PageLoad,
            scrollbar::ScrollableElement,
            song_table::format_artist_line,
        },
        variables::Variables,
        views::{
            ActiveView, AppView,
            catalog::{catalog_item_badges, origin_badges},
        },
    },
};
use gpui::{prelude::FluentBuilder, *};
use std::collections::HashMap;
use tracing::warn;

pub struct HomeView {
    recently_played: Vec<RecentItem>,
    badges: HashMap<String, Vec<SourceBadge>>,
    badges_task: Option<Task<()>>,
    apple_recently_played: Vec<Item>,
    recently_played_offset: usize,
    recently_added: Vec<RecentItem>,
    recently_added_offset: usize,

    catalog_source: Option<Cuid>,
    shelves: Vec<(Shelf, usize)>,
    source_task: Option<Task<()>>,
    shelves_task: Option<Task<()>>,
    container_width: Option<f32>,
    context_menu: Entity<ContextMenu>,
    wheel_accum: f32,
}

const HOME_RECENT_ITEMS_LIMIT: i64 = 100;
const WHEEL_PAGE_PIXELS: f32 = 60.0;

#[derive(Clone, Copy)]
enum Section {
    Played,
    Added,
    Shelf(usize),
}

impl HomeView {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            recently_played: Vec::new(),
            badges: HashMap::new(),
            badges_task: None,
            apple_recently_played: Vec::new(),
            recently_played_offset: 0,
            recently_added: Vec::new(),
            recently_added_offset: 0,
            catalog_source: None,
            shelves: Vec::new(),
            source_task: None,
            shelves_task: None,
            container_width: None,
            context_menu: cx.new(|_| ContextMenu::new()),
            wheel_accum: 0.0,
        };

        cx.observe_global::<HomeDataChanged>(|this, cx| {
            this.load_recently_played(cx);
        })
        .detach();

        cx.observe_global::<LibraryDataChanged>(|this, cx| {
            this.load_recently_added(cx);
            this.check_catalog(cx);
        })
        .detach();

        cx.observe_global::<ServersChanged>(|this, cx| {
            this.check_catalog(cx);
        })
        .detach();

        cx.observe_global::<ActiveView>(|this, cx| {
            if cx.global::<ActiveView>().0 == AppView::Home {
                this.check_catalog(cx);
            }
        })
        .detach();

        view.check_catalog(cx);
        view.load_recently_played(cx);
        view.load_recently_added(cx);
        view
    }

    fn load_recently_played(&mut self, cx: &mut Context<Self>) {
        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let items = bg
                .spawn(async move {
                    db.get_recently_played(HOME_RECENT_ITEMS_LIMIT)
                        .unwrap_or_default()
                })
                .await;

            cx.update(|cx| {
                this.update(cx, |this, cx| {
                    this.recently_played = items;
                    this.refresh_badges(cx);
                    cx.notify();
                })
            })
            .ok();
        })
        .detach();
    }

    fn load_recently_added(&mut self, cx: &mut Context<Self>) {
        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let items = bg
                .spawn(async move {
                    db.get_recently_added(HOME_RECENT_ITEMS_LIMIT)
                        .unwrap_or_default()
                })
                .await;

            cx.update(|cx| {
                this.update(cx, |this, cx| {
                    this.recently_added = items;
                    this.refresh_badges(cx);
                    cx.notify();
                })
            })
            .ok();
        })
        .detach();
    }

    fn check_catalog(&mut self, cx: &mut Context<Self>) {
        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();

        self.source_task = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
            let server = bg
                .spawn(async move { catalog::source(&db).ok().flatten() })
                .await;

            cx.update(|cx| {
                this.update(cx, |this, cx| {
                    let id = server.as_ref().map(|server| server.id.clone());
                    if id == this.catalog_source {
                        return;
                    }
                    this.catalog_source = id;
                    this.shelves.clear();
                    this.shelves_task = server.map(|server| Self::load_shelves(server, cx));
                    cx.notify();
                })
            })
            .ok();
        }));
    }

    fn load_shelves(server: Server, cx: &mut Context<Self>) -> Task<()> {
        let loading = PageLoad::start(AppView::Home);
        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let shelves = bg
                .spawn(async move { catalog::request(&db, &server, |c| c.shelves()) })
                .await;
            drop(loading);

            cx.update(|cx| {
                this.update(cx, |this, cx| {
                    match shelves {
                        Ok(shelves) => {
                            this.apple_recently_played = shelves
                                .iter()
                                .filter(|shelf| shelf.recently_played)
                                .flat_map(|shelf| shelf.items.iter().cloned())
                                .collect();
                            this.shelves = shelves
                                .into_iter()
                                .filter(|shelf| !shelf.recently_played)
                                .map(|shelf| (shelf, 0))
                                .collect();
                        }
                        Err(e) => {
                            warn!("could not load the catalog shelves: {e:#}");
                            this.catalog_source = None;
                        }
                    }
                    this.refresh_badges(cx);
                    cx.notify();
                })
            })
            .ok();
        })
    }

    fn refresh_badges(&mut self, cx: &mut Context<Self>) {
        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();
        let local: Vec<RecentItem> = self
            .recently_played
            .iter()
            .chain(&self.recently_added)
            .cloned()
            .collect();
        let remote: Vec<Item> = self
            .shelves
            .iter()
            .flat_map(|(shelf, _)| &shelf.items)
            .chain(&self.apple_recently_played)
            .cloned()
            .collect();

        self.badges_task = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
            let badges = bg
                .spawn(async move {
                    let mut badges: HashMap<String, Vec<SourceBadge>> = remote
                        .iter()
                        .map(|item| item.id.to_string())
                        .zip(catalog_item_badges(&db, &remote))
                        .collect();
                    badges.extend(local.iter().map(|item| {
                        let (kind, id) = match item {
                            RecentItem::Song { id, .. } => (ItemKind::Song, id),
                            RecentItem::Album { id, .. } => (ItemKind::Album, id),
                        };
                        (id.to_string(), origin_badges(&db, kind, id))
                    }));
                    badges
                })
                .await;

            cx.update(|cx| {
                this.update(cx, |this, cx| {
                    this.badges = badges;
                    cx.notify();
                })
            })
            .ok();
        }));
    }

    fn section_badges(
        &self,
        keys: impl Iterator<Item = String>,
    ) -> (Option<SourceBadge>, Vec<Vec<SourceBadge>>) {
        let mut cards: Vec<_> = keys
            .map(|key| self.badges.get(&key).cloned().unwrap_or_default())
            .collect();
        let title = lift_apple_badge(&mut cards);
        (title, cards)
    }

    fn calculate_layout(&self) -> usize {
        card_columns(self.container_width)
    }

    fn handle_wheel(
        &mut self,
        section: Section,
        event: &ScrollEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !event.modifiers.secondary(cx) {
            return;
        }
        cx.stop_propagation();

        let dy: f32 = event
            .delta
            .pixel_delta(window.line_height(), window.viewport_size())
            .y
            .into();
        let direction = if event.delta.precise() {
            self.wheel_accum += dy;
            if self.wheel_accum <= -WHEEL_PAGE_PIXELS {
                self.wheel_accum = 0.0;
                1
            } else if self.wheel_accum >= WHEEL_PAGE_PIXELS {
                self.wheel_accum = 0.0;
                -1
            } else {
                0
            }
        } else if dy < 0.0 {
            1
        } else if dy > 0.0 {
            -1
        } else {
            0
        };

        if direction != 0 {
            self.page(section, direction > 0, cx);
        }
    }

    fn page(&mut self, section: Section, forward: bool, cx: &mut Context<Self>) {
        let items_per_page = self.calculate_layout();
        let (offset, item_count) = match section {
            Section::Played => (&mut self.recently_played_offset, self.recently_played.len()),
            Section::Added => (&mut self.recently_added_offset, self.recently_added.len()),
            Section::Shelf(index) => match self.shelves.get_mut(index) {
                Some((shelf, offset)) => (offset, shelf.items.len()),
                None => return,
            },
        };
        if forward {
            Self::scroll_offset_right(offset, item_count, items_per_page);
        } else {
            Self::scroll_offset_left(offset, items_per_page);
        }
        cx.notify();
    }

    fn scroll_offset_left(offset: &mut usize, items_per_page: usize) {
        if *offset >= items_per_page {
            *offset -= items_per_page;
        } else {
            *offset = 0;
        }
    }

    fn scroll_offset_right(offset: &mut usize, item_count: usize, items_per_page: usize) {
        let max_offset = item_count.saturating_sub(items_per_page);
        if *offset + items_per_page <= max_offset {
            *offset += items_per_page;
        } else {
            *offset = max_offset;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn section(
        &self,
        section: Section,
        id: SharedString,
        title: SharedString,
        content: AnyElement,
        offset: usize,
        item_count: usize,
        badge: Option<SourceBadge>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let variables = *cx.global::<Variables>();
        let items_per_page = self.calculate_layout();
        let element_id = |part: &str| SharedString::from(format!("{id}-{part}"));

        flex_col()
            .id(ElementId::Name(element_id("section")))
            .w_full()
            .on_scroll(cx.listener(move |this, event, window, cx| {
                this.handle_wheel(section, event, window, cx);
            }))
            .child(
                flex_row()
                    .w_full()
                    .id(ElementId::Name(element_id("header")))
                    .child(
                        div()
                            .id(ElementId::Name(element_id("title")))
                            .flex()
                            .items_center()
                            .gap(px(variables.padding_16))
                            .child(title)
                            .when_some(badge, |this, badge| {
                                this.child(crate::ui::components::icons::source_badge(
                                    &badge, &variables,
                                ))
                            })
                            .font_weight(FontWeight(600.0))
                            .text_size(px(18.0)),
                    )
                    .child(
                        flex_row()
                            .id(ElementId::Name(element_id("arrows")))
                            .m(px(-8.0))
                            .child(
                                Button::new(element_id("left"))
                                    .icon(icons::ARROW_LEFT)
                                    .disabled(offset == 0)
                                    .on_click(cx.listener(move |this, _event, _window, cx| {
                                        this.page(section, false, cx);
                                    })),
                            )
                            .child(
                                Button::new(element_id("right"))
                                    .icon(icons::ARROW_RIGHT)
                                    .disabled(offset + items_per_page >= item_count)
                                    .on_click(cx.listener(move |this, _event, _window, cx| {
                                        this.page(section, true, cx);
                                    })),
                            ),
                    )
                    .items_center()
                    .justify_between(),
            )
            .child(content)
            .gap(px(variables.padding_16))
    }
}

pub(super) fn catalog_tile(id: String, item: &Item) -> Card {
    let subtitle = match item.kind {
        ItemKind::Album => [item.year(), Some(item.artist.as_str())]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" \u{00B7} "),
        ItemKind::Song | ItemKind::Playlist => item.artist.clone(),
        ItemKind::Artist => String::new(),
    };
    let is_song = item.kind == ItemKind::Song;
    let play_item = item.clone();
    let open_item = item.clone();

    Card::new(id, item.title.clone())
        .when(!subtitle.is_empty(), |card| card.subtitle(subtitle))
        .image_uri(item.artwork.as_deref().and_then(remote_cover_uri))
        .when(item.kind == ItemKind::Artist, |card| {
            card.image_shape(CardImageShape::Circle)
        })
        .when(item.kind != ItemKind::Artist, |card| {
            card.on_play(move |_window, cx| play_catalog_item(play_item.clone(), cx))
        })
        .when(!is_song && !item.is_station(), |card| {
            card.on_mouse_down(MouseButton::Left, move |_event, window, cx| {
                open_catalog(open_item.clone(), window, cx);
            })
        })
}

fn catalog_song_tile(id: String, item: &Item, context_menu: Entity<ContextMenu>) -> Card {
    let item_for_menu = item.clone();
    catalog_tile(id, item).on_mouse_down(MouseButton::Right, move |event, _window, cx| {
        let db = cx.global::<Database>();
        let song_id = catalog::playable(db, std::slice::from_ref(&item_for_menu))
            .inspect_err(|e| warn!("could not compare with the library: {e:#}"))
            .ok()
            .and_then(|ids| ids.into_iter().next())
            .unwrap_or_else(|| catalog::hold(db, &item_for_menu));
        let items = song_context_menu_items(song_id, cx);
        context_menu.update(cx, |menu, cx| {
            menu.show(event.position, items, cx);
        });
    })
}

pub(super) fn catalog_menu_tile(
    id: String,
    item: &Item,
    context_menu: Entity<ContextMenu>,
) -> Card {
    let item_for_menu = item.clone();
    catalog_tile(id, item).on_mouse_down(MouseButton::Right, move |event, _window, cx| {
        let items = catalog_context_menu_items(item_for_menu.clone(), cx);
        context_menu.update(cx, |menu, cx| {
            menu.show(event.position, items, cx);
        });
    })
}

fn recent_key(item: &RecentItem) -> String {
    match item {
        RecentItem::Song { id, .. } | RecentItem::Album { id, .. } => id.to_string(),
    }
}

fn badges_at(badges: &[Vec<SourceBadge>], index: usize) -> Vec<SourceBadge> {
    badges.get(index).cloned().unwrap_or_default()
}

fn shelf_content(
    index: usize,
    shelf: &Shelf,
    offset: usize,
    items_per_page: usize,
    badges: &[Vec<SourceBadge>],
    context_menu: Entity<ContextMenu>,
) -> AnyElement {
    let visible = shelf.items.iter().skip(offset).take(items_per_page);
    let spacer_count = items_per_page.saturating_sub(visible.len());

    flex_row()
        .id(ElementId::Name(format!("shelf-{index}-grid").into()))
        .w_full()
        .gap(px(CARD_GRID_GAP))
        .children(visible.enumerate().map(|(position, item)| {
            let id = format!("shelf-{index}-item-{}", offset + position);
            let card = if item.kind == ItemKind::Song {
                catalog_song_tile(id, item, context_menu.clone())
            } else {
                catalog_menu_tile(id, item, context_menu.clone())
            };
            card.badges(badges_at(badges, offset + position))
        }))
        .children((0..spacer_count).map(|_| card_spacer()))
        .into_any_element()
}

fn recent_item_tile(
    id_prefix: &'static str,
    idx: usize,
    item: RecentItem,
    context_menu: Entity<ContextMenu>,
) -> Card {
    let (item_id, title, subtitle, subtitle_ranges, cover_uri, is_song) = match item.clone() {
        RecentItem::Song {
            id,
            title,
            artist_name,
            image_id,
        } => {
            let (artist, ranges) = format_artist_line(&artist_name);
            (id, title.clone(), artist, ranges, image_id.clone(), true)
        }
        RecentItem::Album {
            id,
            title,
            artist_name,
            image_id,
            year,
        } => {
            let (artist_str, artist_ranges) = format_artist_line(&artist_name);
            let (subtitle, ranges) = if let Some(y) = year {
                let prefix = format!("{} \u{00B7} ", y);
                let prefix_len = prefix.len();
                let subtitle = format!("{}{}", prefix, artist_str);
                let ranges: Vec<std::ops::Range<usize>> = artist_ranges
                    .into_iter()
                    .map(|r| (r.start + prefix_len)..(r.end + prefix_len))
                    .collect();
                (subtitle, ranges)
            } else {
                (artist_str, artist_ranges)
            };
            (id, title.clone(), subtitle, ranges, image_id.clone(), false)
        }
    };
    let play_item_id = item_id.clone();
    let menu_item_id = item_id.clone();
    let nav_album_id = if !is_song {
        Some(item_id.clone())
    } else {
        None
    };

    let fallback = if is_song {
        ImageRequest::Track(item_id.clone())
    } else {
        ImageRequest::Album(item_id.clone())
    };

    Card::new(format!("{id_prefix}-item-{idx}"), title)
        .subtitle(subtitle)
        .subtitle_artist_ranges(subtitle_ranges)
        .image_uri(Some(crate::ui::assets::cover_uri(
            cover_uri.as_deref(),
            fallback,
        )))
        .on_play(move |_window, cx| {
            if is_song {
                play_song_now(play_item_id.clone(), cx);
            } else {
                play_album_now(play_item_id.clone(), cx);
            }
        })
        .when_some(nav_album_id, |card, album_id| {
            card.on_mouse_down(MouseButton::Left, move |_event, window, cx| {
                open_album(album_id.clone(), window, cx);
            })
        })
        .on_mouse_down(MouseButton::Right, move |event, _window, cx| {
            let menu_items = if is_song {
                song_context_menu_items(menu_item_id.clone(), cx)
            } else {
                album_context_menu_items(menu_item_id.clone(), cx)
            };
            context_menu.update(cx, |menu, cx| {
                menu.show(event.position, menu_items, cx);
            });
        })
}

#[derive(Clone)]
enum PlayedHomeItem {
    Local(RecentItem),
    Apple(Item),
}

fn played_home_key(title: &str, artist: &str) -> String {
    format!(
        "{}\0{}",
        title.trim().to_lowercase(),
        artist.trim().to_lowercase()
    )
}

fn played_home_items(local: &[RecentItem], apple: &[Item]) -> Vec<PlayedHomeItem> {
    let mut seen: std::collections::HashSet<String> = local
        .iter()
        .map(|item| match item {
            RecentItem::Song {
                title, artist_name, ..
            }
            | RecentItem::Album {
                title, artist_name, ..
            } => played_home_key(title, artist_name.as_deref().unwrap_or_default()),
        })
        .collect();
    let mut items: Vec<_> = local.iter().cloned().map(PlayedHomeItem::Local).collect();
    items.extend(apple.iter().filter_map(|item| {
        let key = played_home_key(&item.title, &item.artist);
        seen.insert(key)
            .then(|| PlayedHomeItem::Apple(item.clone()))
    }));
    items
}

fn played_home_content(
    items: &[PlayedHomeItem],
    offset: usize,
    items_per_page: usize,
    badges: &[Vec<SourceBadge>],
    context_menu: Entity<ContextMenu>,
) -> AnyElement {
    let visible: Vec<_> = items
        .iter()
        .skip(offset)
        .take(items_per_page)
        .enumerate()
        .collect();
    let spacer_count = items_per_page.saturating_sub(visible.len());
    flex_row()
        .id("recently-played-grid")
        .w_full()
        .gap(px(CARD_GRID_GAP))
        .children(visible.into_iter().map(|(index, item)| {
            let position = offset + index;
            let id = format!("recently-played-item-{position}");
            let card = match item {
                PlayedHomeItem::Local(item) => recent_item_tile(
                    "recently-played",
                    position,
                    item.clone(),
                    context_menu.clone(),
                ),
                PlayedHomeItem::Apple(item) if item.kind == ItemKind::Song => {
                    catalog_song_tile(id, item, context_menu.clone())
                }
                PlayedHomeItem::Apple(item) => catalog_menu_tile(id, item, context_menu.clone()),
            };
            card.badges(badges_at(badges, position))
        }))
        .children((0..spacer_count).map(|_| card_spacer()))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn recent_items_content(
    section_id: &'static str,
    items: &[RecentItem],
    offset: usize,
    items_per_page: usize,
    badges: &[Vec<SourceBadge>],
    variables: &Variables,
    context_menu: Entity<ContextMenu>,
) -> AnyElement {
    if items.is_empty() {
        return flex_row()
            .id(ElementId::Name(format!("{section_id}-empty").into()))
            .w_full()
            .child("No Data")
            .text_color(variables.text_secondary)
            .into_any_element();
    }

    let visible_items: Vec<_> = items
        .iter()
        .skip(offset)
        .take(items_per_page)
        .enumerate()
        .collect();
    let spacer_count = items_per_page.saturating_sub(visible_items.len());

    flex_row()
        .id(ElementId::Name(format!("{section_id}-grid").into()))
        .w_full()
        .gap(px(CARD_GRID_GAP))
        .children(visible_items.into_iter().map(|(idx, item)| {
            recent_item_tile(section_id, offset + idx, item.clone(), context_menu.clone())
                .badges(badges_at(badges, offset + idx))
        }))
        .children((0..spacer_count).map(|_| card_spacer()))
        .into_any_element()
}

impl Render for HomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let variables = *cx.global::<Variables>();
        let context_menu = self.context_menu.clone();

        self.container_width = Some(content_width(window, cx));

        let items_per_page = self.calculate_layout();
        let played_items = played_home_items(&self.recently_played, &self.apple_recently_played);

        let (played_badge, played_badges) =
            self.section_badges(played_items.iter().map(|item| match item {
                PlayedHomeItem::Local(item) => recent_key(item),
                PlayedHomeItem::Apple(item) => item.id.to_string(),
            }));
        let (added_badge, added_badges) =
            self.section_badges(self.recently_added.iter().map(recent_key));
        let recently_played_content = played_home_content(
            &played_items,
            self.recently_played_offset,
            items_per_page,
            &played_badges,
            context_menu.clone(),
        );
        let recently_added_content = recent_items_content(
            "recently-added",
            &self.recently_added,
            self.recently_added_offset,
            items_per_page,
            &added_badges,
            &variables,
            context_menu.clone(),
        );

        let recently_played = self.section(
            Section::Played,
            "recently-played".into(),
            "Recently Played".into(),
            recently_played_content,
            self.recently_played_offset,
            played_items.len(),
            played_badge,
            cx,
        );
        let recently_added = self.section(
            Section::Added,
            "recently-added".into(),
            "Recently Added".into(),
            recently_added_content,
            self.recently_added_offset,
            self.recently_added.len(),
            added_badge,
            cx,
        );
        let shelves: Vec<_> = self
            .shelves
            .iter()
            .enumerate()
            .map(|(index, (shelf, offset))| {
                let (badge, badges) =
                    self.section_badges(shelf.items.iter().map(|item| item.id.to_string()));
                self.section(
                    Section::Shelf(index),
                    format!("shelf-{index}").into(),
                    shelf.title.clone().into(),
                    shelf_content(
                        index,
                        shelf,
                        *offset,
                        items_per_page,
                        &badges,
                        context_menu.clone(),
                    ),
                    *offset,
                    shelf.items.len(),
                    badge,
                    cx,
                )
            })
            .collect();

        div()
            .id("home-container")
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .id("home-scroll-container")
                    .flex_1()
                    .size_full()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .page()
                    .child(
                        flex_col()
                            .id("home-content")
                            .pt(px(variables.padding_24))
                            .px(px(variables.padding_24))
                            .pb(px(variables.padding_24))
                            .gap(px(variables.padding_24))
                            .child(
                                flex_row()
                                    .id("home-welcome")
                                    .relative()
                                    .overflow_hidden()
                                    .w_full()
                                    .h(px(100.0))
                                    .text_color(variables.accent)
                                    .child(
                                        div()
                                            .absolute()
                                            .top_0()
                                            .left_0()
                                            .whitespace_nowrap()
                                            .child(
                                                r"
                __
 _      _____  / /________  ____ ___  ___
| | /| / / _ \/ / ___/ __ \/ __ `__ \/ _ \
| |/ |/ /  __/ / /__/ /_/ / / / / / /  __/
|__/|__/\___/_/\___/\____/_/ /_/ /_/\___/ ",
                                            ),
                                    ),
                            )
                            .child(recently_played)
                            .child(recently_added)
                            .children(shelves),
                    )
                    .child(self.context_menu.clone()),
            )
    }
}
