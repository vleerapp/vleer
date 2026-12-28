use crate::ui::components::nav::open_playlist;
use crate::ui::components::scrollbar::PageScroll;
use crate::ui::components::scroller::SmoothScrollable;
use crate::ui::core_glue::play_playlist_now;
use gpui::{Context, IntoElement, Render, prelude::FluentBuilder, *};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    data::{
        db::Database,
        models::{PlaylistListItem, SourceBadge},
    },
    ui::{
        components::{
            card::{
                CARD_GRID_GAP, CARD_TEXT_HEIGHT, Card, ViewportWidth, card_columns,
                card_row_height, card_spacer,
            },
            context_menu::{ContextMenu, LibraryDataChanged, playlist_context_menu_items},
            div::{flex_col, flex_row},
            scrollbar::{Scrollbar, ScrollbarAxis, ScrollbarHandle},
        },
        layout::{SidePanel, library::Search},
        variables::Variables,
        views::{ActiveView, AppView},
    },
};

pub struct PlaylistsView {
    page_size: usize,
    total_count: usize,
    page_cache: FxHashMap<usize, (u64, Vec<PlaylistListItem>)>,
    page_pending: FxHashSet<(u64, usize)>,
    last_query: String,
    query_version: u64,
    pending_query: Option<String>,
    request_version: u64,
    request_task: Option<Task<()>>,
    request_inflight: bool,
    container_width: Option<f32>,
    scroll_handle: UniformListScrollHandle,
    context_menu: Entity<ContextMenu>,
}

impl PlaylistsView {
    fn start_next_query_request(&mut self, cx: &mut Context<Self>) {
        let Some(query) = self.pending_query.clone() else {
            return;
        };

        self.request_inflight = true;
        let request_version = self.request_version;
        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();
        let page_size = self.page_size as i64;

        let task = cx.spawn(async move |this, cx: &mut AsyncApp| {
            let query_for_spawn = query.clone();
            let (count, first_page) = bg
                .spawn(async move {
                    let count = db.count_playlists(&query_for_spawn).unwrap_or(0).max(0) as usize;
                    let first_page = if count > 0 {
                        db.get_playlists(&query_for_spawn, 0, page_size)
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    (count, first_page)
                })
                .await;

            cx.update(|cx| {
                this.update(cx, |this, cx| {
                    if this.request_version != request_version
                        || this.pending_query.as_deref() != Some(query.as_str())
                    {
                        this.request_inflight = false;
                        if this.pending_query.is_some() {
                            this.start_next_query_request(cx);
                        }
                        return;
                    }

                    let data_changed = this.last_query != query
                        || this.total_count != count
                        || this
                            .page_cache
                            .get(&0)
                            .map_or(!first_page.is_empty(), |(_, existing)| {
                                existing != &first_page
                            });

                    this.query_version = this.query_version.wrapping_add(1);
                    let fresh = this.query_version;
                    if this.last_query != query {
                        this.page_cache.clear();
                    }
                    this.last_query = query;
                    this.page_pending.clear();
                    this.total_count = count;
                    if count > 0 {
                        this.page_cache.insert(0, (fresh, first_page));
                    }
                    this.pending_query = None;
                    this.request_inflight = false;

                    if data_changed {
                        cx.notify();
                    }

                    if this.pending_query.is_some() {
                        this.start_next_query_request(cx);
                    }
                })
            })
            .ok();
        });
        self.request_task = Some(task);
    }

    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial_query = cx.global::<Search>().query.trim().to_string();
        let mut view = Self {
            page_size: 60,
            total_count: 0,
            page_cache: FxHashMap::default(),
            page_pending: FxHashSet::default(),
            last_query: initial_query.clone(),
            query_version: 0,
            pending_query: None,
            request_version: 0,
            request_task: None,
            request_inflight: false,
            container_width: None,
            scroll_handle: UniformListScrollHandle::default(),
            context_menu: cx.new(|_| ContextMenu::new()),
        };

        if cx.global::<ActiveView>().0 == AppView::Playlists {
            view.request_query(initial_query, cx);
        }

        cx.observe_global::<Search>(|this, cx| {
            if cx.global::<ActiveView>().0 != AppView::Playlists {
                return;
            }
            let query = cx.global::<Search>().query.trim().to_string();
            this.request_query(query, cx);
        })
        .detach();

        cx.observe_global::<ActiveView>(|this, cx| {
            if cx.global::<ActiveView>().0 != AppView::Playlists {
                return;
            }
            let query = cx.global::<Search>().query.trim().to_string();
            this.request_query(query, cx);
        })
        .detach();

        cx.observe_global::<LibraryDataChanged>(|this, cx| {
            this.refresh(cx);
        })
        .detach();

        view
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.page_pending.clear();
        self.pending_query = Some(self.last_query.clone());
        self.request_version = self.request_version.wrapping_add(1);
        if !self.request_inflight {
            self.start_next_query_request(cx);
        }
    }

    fn request_query(&mut self, query: String, cx: &mut Context<Self>) {
        if query == self.last_query && self.pending_query.is_none() && !self.page_cache.is_empty() {
            return;
        }
        if self.pending_query.as_deref() == Some(query.as_str()) {
            return;
        }

        self.pending_query = Some(query.clone());
        self.request_version = self.request_version.wrapping_add(1);
        if !self.request_inflight {
            self.start_next_query_request(cx);
        }
    }

    fn ensure_page(&mut self, page: usize, cx: &mut Context<Self>) {
        let pending_key = (self.query_version, page);
        let fresh = self
            .page_cache
            .get(&page)
            .is_some_and(|(version, _)| *version == self.query_version);
        if fresh || self.page_pending.contains(&pending_key) {
            return;
        }

        self.page_pending.insert(pending_key);

        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();
        let query = self.last_query.clone();
        let query_version = self.query_version;
        let page_size = self.page_size;
        let offset = (page * page_size) as i64;

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let query_for_spawn = query.clone();
            let playlists = bg
                .spawn(async move {
                    db.get_playlists(&query_for_spawn, offset, page_size as i64)
                        .unwrap_or_default()
                })
                .await;

            cx.update(|cx| {
                this.update(cx, |this, cx| {
                    if this.last_query != query || this.query_version != query_version {
                        this.page_pending.remove(&(query_version, page));
                        return;
                    }
                    this.page_cache.insert(page, (query_version, playlists));
                    this.page_pending.remove(&(query_version, page));
                    cx.notify();
                })
            })
            .ok();
        })
        .detach();
    }

    fn ensure_pages_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        items_per_row: usize,
        cx: &mut Context<Self>,
    ) {
        if self.total_count == 0 {
            return;
        }

        let start_item = range.start.saturating_mul(items_per_row);
        let end_item = range
            .end
            .saturating_mul(items_per_row)
            .min(self.total_count);
        if start_item >= end_item {
            return;
        }

        let page_start = start_item / self.page_size;
        let page_end = (end_item - 1) / self.page_size;
        let buffer = 1usize;

        let begin = page_start.saturating_sub(buffer);
        let end = page_end.saturating_add(buffer);

        for page in begin..=end {
            self.ensure_page(page, cx);
        }
    }

    fn get_playlist_at(&self, index: usize) -> Option<PlaylistListItem> {
        let page = index / self.page_size;
        let offset = index % self.page_size;
        self.page_cache
            .get(&page)
            .and_then(|(_, playlists)| playlists.get(offset))
            .cloned()
    }

    fn calculate_layout(&self) -> usize {
        card_columns(self.container_width)
    }
}

pub(super) fn playlist_tile(
    id: String,
    playlist: &PlaylistListItem,
    badges: Vec<SourceBadge>,
    context_menu: Entity<ContextMenu>,
) -> Card {
    let subtitle = format!(
        "{} song{}",
        playlist.song_count,
        if playlist.song_count == 1 { "" } else { "s" }
    );

    let playlist_id = playlist.id.clone();
    let play_id = playlist_id.clone();
    let nav_id = playlist_id.clone();

    Card::new(id, playlist.name.clone())
        .badges(badges)
        .subtitle(subtitle)
        .image_uri(
            playlist
                .image_id
                .as_deref()
                .map(|id| format!("!image://{id}")),
        )
        .on_play(move |_window, cx| {
            play_playlist_now(play_id.clone(), cx);
        })
        .on_mouse_down(MouseButton::Left, move |_event, window, cx| {
            open_playlist(nav_id.clone(), window, cx);
        })
        .on_mouse_down(MouseButton::Right, move |event, _window, cx| {
            let items = playlist_context_menu_items(playlist_id.clone(), cx);
            context_menu.update(cx, |menu, cx| {
                menu.show(event.position, items, cx);
            });
        })
}

impl Render for PlaylistsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        cx.global::<PageScroll>()
            .clone()
            .claim(self.scroll_handle.clone(), window);
        let variables = cx.global::<Variables>();
        let side_panel = cx.global::<SidePanel>();

        let bounds = window.bounds();
        let window_width: f32 = bounds.size.width.into();
        let mut estimated_width = window_width - 300.0 - 98.0;
        if side_panel.is_open() {
            estimated_width -= 316.0;
        }
        if let Some(width) = cx.global::<ViewportWidth>().get() {
            self.container_width = Some((width - variables.padding_24 * 2.0).max(1.0));
        } else if estimated_width > 0.0 {
            self.container_width = Some(estimated_width);
        }

        let items_per_row = self.calculate_layout();
        let items_per_row = items_per_row.max(1);
        let row_height = card_row_height(
            self.container_width.unwrap_or(1000.0),
            items_per_row,
            true,
            cx.global::<Database>().has_servers(),
        );

        let row_count = if self.total_count == 0 {
            0
        } else {
            self.total_count.div_ceil(items_per_row)
        };

        let view_handle = cx.entity();
        let context_menu = self.context_menu.clone();

        let grid_content = if row_count == 0 {
            flex_row()
                .id("playlists-empty")
                .w_full()
                .p(px(variables.padding_24))
                .child("No Playlists Found")
                .text_color(variables.text_secondary)
                .into_any_element()
        } else {
            let scroll_handle = self.scroll_handle.clone();

            div()
                .size_full()
                .child(
                    uniform_list(
                        ElementId::Name("playlists-rows".into()),
                        row_count,
                        move |range, _, cx| {
                            view_handle.update(cx, |this, cx| {
                                this.ensure_pages_for_range(range.clone(), items_per_row, cx);
                            });

                            range
                                .map(|row_idx| {
                                    let variables = cx.global::<Variables>();
                                    let mut row = flex_row()
                                        .id(ElementId::Name(
                                            format!("playlists-row-{}", row_idx).into(),
                                        ))
                                        .w_full()
                                        .items_start()
                                        .px(px(variables.padding_24))
                                        .gap(px(CARD_GRID_GAP))
                                        .pb(px(CARD_GRID_GAP))
                                        .h(px(row_height));

                                    for col_idx in 0..items_per_row {
                                        let item_idx = row_idx * items_per_row + col_idx;
                                        if item_idx >= view_handle.read(cx).total_count {
                                            break;
                                        }

                                        let playlist_opt =
                                            view_handle.read(cx).get_playlist_at(item_idx);

                                        if let Some(playlist) = playlist_opt {
                                            let badges = cx
                                                .global::<Database>()
                                                .playlist_origin(&playlist.id)
                                                .badges();
                                            row = row.child(playlist_tile(
                                                format!("playlist-item-{}", item_idx),
                                                &playlist,
                                                badges,
                                                context_menu.clone(),
                                            ));
                                        } else {
                                            row = row.child(
                                                div()
                                                    .id(ElementId::Name(
                                                        format!(
                                                            "playlist-placeholder-{}",
                                                            item_idx
                                                        )
                                                        .into(),
                                                    ))
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(8.0))
                                                    .child(
                                                        div()
                                                            .w_full()
                                                            .aspect_square()
                                                            .bg(variables.border),
                                                    )
                                                    .child(
                                                        div().h(px(CARD_TEXT_HEIGHT * 2.0 + 4.0)),
                                                    ),
                                            );
                                        }
                                    }

                                    let filled = view_handle
                                        .read(cx)
                                        .total_count
                                        .saturating_sub(row_idx * items_per_row)
                                        .min(items_per_row);
                                    for _ in filled..items_per_row {
                                        row = row.child(card_spacer());
                                    }

                                    row.into_any_element()
                                })
                                .collect()
                        },
                    )
                    .track_scroll(&scroll_handle)
                    .size_full()
                    .pt(px(variables.padding_24))
                    .pb(px(variables.padding_24 - CARD_GRID_GAP)),
                )
                .into_any_element()
        };

        flex_col()
            .size_full()
            .child(
                div()
                    .id("playlists-scroll-container")
                    .flex_1()
                    .size_full()
                    .min_h_0()
                    .relative()
                    .child(
                        div()
                            .id("playlists-content")
                            .size_full()
                            .child(grid_content),
                    )
                    .child(self.context_menu.clone()),
            )
            .when(row_count > 0, |this| {
                let scroll_handle = self.scroll_handle.clone();
                let padding_extra =
                    px(variables.padding_24 + (variables.padding_24 - CARD_GRID_GAP));
                let mut content_size = scroll_handle.content_size();
                content_size.height += padding_extra;
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .bottom_0()
                        .left_0()
                        .child(
                            Scrollbar::new(&scroll_handle)
                                .axis(ScrollbarAxis::Vertical)
                                .scroll_size(content_size),
                        ),
                )
            })
            .smooth_scroll(&self.scroll_handle)
    }
}
