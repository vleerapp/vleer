use crate::data::config::Config;
use crate::data::db::Database;
use crate::data::images::priority;
use crate::data::models::{Cuid, Origin, ServerKind, Song};
use crate::data::streaming::APPLE_PLAYABLE;
use crate::media::playback::{Playback, report_unavailable};
use crate::media::queue::Queue;
use crate::ui::assets::image_cache::view_image_cache;
use crate::ui::assets::{ImageRequest, cover_uri};

use crate::ui::components::context_menu::{
    ContextMenu, QueueChanged, song_context_menu_items, song_in_playlist_context_menu_items,
};
use crate::ui::components::div::{flex_col, flex_row};
use crate::ui::components::icons::{self, badges_width, icon, source_badges};
use crate::ui::components::nav::{ArtistLine, SongAlbum};
use crate::ui::components::scrollbar::{PageScroll, Scrollbar, ScrollbarAxis, ScrollbarHandle};
use crate::ui::components::scroller::{ShiftAnimator, SmoothScrollable, drive_shift};
use crate::ui::variables::Variables;
use crate::ui::views::AppView;
use gpui::{prelude::*, *};
use rustc_hash::FxHashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use tracing::debug;

const ANIMATION_FPS: f32 = 15.0;
const COVER_SIZE: f32 = 36.0;
const ROW_PITCH: f32 = COVER_SIZE + 16.0;
const SOURCE_MIN_WIDTH: f32 = 6.0 * 8.5 + 40.0;
const SOURCE_MAX_WIDTH: f32 = 360.0;
const GENRE_HIDE_WIDTH: f32 = 800.0;
const ALBUM_HIDE_WIDTH: f32 = 600.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColumnSize {
    Fixed(f32),
    Flex(),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SongColumn {
    Number,
    Title,
    Album,
    Genre,
    Duration,
    Source,
}

impl SongColumn {
    fn name(&self) -> &'static str {
        match self {
            SongColumn::Number => "#",
            SongColumn::Title => "Title",
            SongColumn::Album => "Album",
            SongColumn::Genre => "Genre",
            SongColumn::Duration => "Duration",
            SongColumn::Source => "Source",
        }
    }

    fn size(&self, number_width: f32, duration_width: f32) -> ColumnSize {
        match self {
            SongColumn::Number => ColumnSize::Fixed(number_width),
            SongColumn::Title => ColumnSize::Flex(),
            SongColumn::Album => ColumnSize::Flex(),
            SongColumn::Duration => ColumnSize::Fixed(duration_width),
            SongColumn::Genre => ColumnSize::Flex(),
            SongColumn::Source => ColumnSize::Fixed(SOURCE_MIN_WIDTH),
        }
    }

    const ALL: [SongColumn; 6] = [
        SongColumn::Number,
        SongColumn::Title,
        SongColumn::Album,
        SongColumn::Genre,
        SongColumn::Source,
        SongColumn::Duration,
    ];
}

#[derive(Clone, Copy, Debug)]
pub struct TableSort {
    pub column: SongColumn,
    pub ascending: bool,
}

#[derive(Clone)]
pub struct SongEntry {
    pub id: Cuid,
    pub title: String,
    pub artist: String,
    pub artist_ranges: Vec<Range<usize>>,
    pub album: String,
    pub album_id: Option<Cuid>,
    pub duration: String,
    pub cover_uri: Option<String>,
    pub track_number: Option<i32>,
    pub genre: String,
    pub entry_id: Option<Cuid>,

    pub remote_only: Option<SharedString>,
}

impl SongEntry {
    fn get_column_value(&self, column: SongColumn) -> SharedString {
        match column {
            SongColumn::Number | SongColumn::Source => unreachable!(),
            SongColumn::Title => self.title.clone().into(),
            SongColumn::Album => self.album.clone().into(),
            SongColumn::Genre => self.genre.clone().into(),
            SongColumn::Duration => self.duration.clone().into(),
        }
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum SortKey {
    Text(String),
    Seconds(u32),
}

fn sort_key(entry: &SongEntry, column: SongColumn) -> SortKey {
    match column {
        SongColumn::Source => SortKey::Seconds(0),
        SongColumn::Number => SortKey::Seconds(entry.track_number.unwrap_or(0).max(0) as u32),
        SongColumn::Title => SortKey::Text(entry.title.to_lowercase()),
        SongColumn::Album => SortKey::Text(entry.album.to_lowercase()),
        SongColumn::Genre => SortKey::Text(entry.genre.to_lowercase()),
        SongColumn::Duration => {
            let (minutes, seconds) = entry.duration.split_once(':').unwrap_or(("0", "0"));
            SortKey::Seconds(
                minutes.parse::<u32>().unwrap_or(0) * 60 + seconds.parse::<u32>().unwrap_or(0),
            )
        }
    }
}

struct SortMemo {
    column: SongColumn,
    ascending: bool,
    len: usize,
    first: usize,
    rows: Vec<Arc<SongEntry>>,
}

pub struct SongSorter {
    source: Rc<std::cell::RefCell<Vec<Arc<SongEntry>>>>,
    memo: std::cell::RefCell<Option<SortMemo>>,
}

impl SongSorter {
    pub fn new(source: Rc<std::cell::RefCell<Vec<Arc<SongEntry>>>>) -> Rc<Self> {
        Rc::new(Self {
            source,
            memo: std::cell::RefCell::new(None),
        })
    }

    pub fn with_rows<R>(
        &self,
        sort: Option<TableSort>,
        f: impl FnOnce(&[Arc<SongEntry>]) -> R,
    ) -> R {
        let source = self.source.borrow();
        let Some(sort) = sort else {
            return f(&source);
        };

        let len = source.len();
        let first = source.first().map_or(0, |e| Arc::as_ptr(e) as usize);
        let mut memo = self.memo.borrow_mut();
        let stale = memo.as_ref().is_none_or(|m| {
            m.column != sort.column
                || m.ascending != sort.ascending
                || m.len != len
                || m.first != first
        });
        if stale {
            let mut rows = source.clone();
            rows.sort_by_cached_key(|e| sort_key(e, sort.column));
            if !sort.ascending {
                rows.reverse();
            }
            *memo = Some(SortMemo {
                column: sort.column,
                ascending: sort.ascending,
                len,
                first,
                rows,
            });
        }
        f(&memo.as_ref().unwrap().rows)
    }
}

pub fn format_duration(millis: i32) -> String {
    let total_secs = millis / 1000;
    format!("{}:{:02}", total_secs / 60, total_secs % 60)
}

pub fn song_entry_from_song(song: &Song) -> Arc<SongEntry> {
    let artists = if song.artists.is_empty() {
        vec!["Unknown".to_string()]
    } else {
        song.artists.clone()
    };
    let (artist, artist_ranges) = join_artists(&artists);
    Arc::new(SongEntry {
        id: song.id.clone(),
        title: song.title.clone(),
        artist,
        artist_ranges,
        album: String::new(),
        album_id: song.album_id.clone(),
        duration: format_duration(song.duration),
        cover_uri: Some(cover_uri(
            song.image_id.as_deref(),
            match &song.album_id {
                Some(album_id) => ImageRequest::Album(album_id.clone()),
                None => ImageRequest::Track(song.id.clone()),
            },
        )),
        track_number: song.track_number,
        genre: String::new(),
        entry_id: None,
        remote_only: None,
    })
}

fn source_width(db: &Database) -> f32 {
    let tags = db.source_tags();
    let local = db.has_local_songs().then_some("Local");
    badges_width(
        local
            .into_iter()
            .chain(tags.iter().map(|tag| tag.name.as_str())),
    )
    .clamp(SOURCE_MIN_WIDTH, SOURCE_MAX_WIDTH)
}

pub fn is_playable(entry: &SongEntry) -> bool {
    entry.remote_only.is_none() || APPLE_PLAYABLE
}

fn queue_following<'a>(cx: &mut App, rows: impl Iterator<Item = &'a Arc<SongEntry>>) {
    let rest: Vec<Cuid> = rows
        .filter(|e| is_playable(e))
        .map(|e| e.id.clone())
        .collect();
    if rest.is_empty() {
        return;
    }
    cx.update_global::<Queue, _>(|q, _| q.add_songs(rest));
    cx.set_global(QueueChanged);
}

pub fn queue_after_handler(rows: Rc<Vec<Arc<SongEntry>>>) -> QueueHandler {
    Rc::new(move |cx, current_id, index, _sort| {
        if rows.get(index).map(|e| &e.id) == Some(&current_id) {
            queue_following(cx, rows.iter().skip(index + 1));
        }
    })
}

pub fn queue_sorted_handler(sorter: Rc<SongSorter>) -> QueueHandler {
    Rc::new(move |cx, current_id, index, sort| {
        sorter.with_rows(sort, |rows| {
            if rows.get(index).map(|e| &e.id) == Some(&current_id) {
                queue_following(cx, rows.iter().skip(index + 1));
            }
        });
    })
}

fn play_row(
    cx: &mut App,
    data: &SongEntry,
    get_queue: Option<&QueueHandler>,
    row_index: usize,
    sort_method: Option<TableSort>,
) {
    if !is_playable(data) {
        report_unavailable();
        return;
    }
    debug!("Songs play click: song_id={}", data.id);

    cx.update_global::<Queue, _>(|queue, _cx| {
        queue.clear();
        queue.add_song(data.id.clone());
    });

    cx.update_global::<Playback, _>(|playback, _cx| {
        playback.play_queue();
    });

    cx.set_global(QueueChanged);

    if let Some(get_queue) = get_queue {
        get_queue(cx, data.id.clone(), row_index, sort_method);
    }
}

pub fn join_artists(artists: &[String]) -> (String, Vec<Range<usize>>) {
    let separator = " \u{00B7} ";
    let mut result = String::new();
    let mut ranges = Vec::new();
    for (i, name) in artists.iter().enumerate() {
        if i > 0 {
            result.push_str(separator);
        }
        let start = result.len();
        result.push_str(name);
        let end = result.len();
        ranges.push(start..end);
    }
    (result, ranges)
}

pub fn format_artist_line(artist_name: &Option<String>) -> (String, Vec<Range<usize>>) {
    let artists: Vec<String> = artist_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|s| s.split(", ").map(|s| s.to_string()).collect())
        .unwrap_or_default();
    if artists.is_empty() {
        let unknown = "Unknown Artist".to_string();
        let len = unknown.len();
        #[allow(clippy::single_range_in_vec_init)]
        (unknown, vec![0..len])
    } else {
        join_artists(&artists)
    }
}

pub type PlaylistContext = Rc<std::cell::RefCell<Option<Cuid>>>;
#[derive(Default)]
pub struct ReorderState {
    from: Option<usize>,
    over: Option<usize>,
}

pub type ReorderHandler = Rc<dyn Fn(&mut App, usize, usize) + 'static>;

#[derive(Clone)]
pub struct ReorderContext {
    state: Entity<ReorderState>,
    on_reorder: ReorderHandler,
    row_width: Rc<std::cell::Cell<Pixels>>,
    cache_view: AppView,
}

#[derive(Clone)]
struct SongDragPayload {
    from_index: usize,
}

struct SongDragPreview {
    item: Entity<SongTableItem>,
    width: Pixels,
    cache_view: AppView,
}

impl Render for SongDragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = cx.global::<Variables>().text;

        div()
            .font_family("Feature Mono")
            .text_size(px(14.0))
            .line_height(px(18.0))
            .text_color(text)
            .w(self.width)
            .shadow_md()
            .image_cache(view_image_cache(self.cache_view))
            .child(self.item.clone())
    }
}

pub fn display_source(display_idx: usize, from: usize, over: usize) -> Option<usize> {
    if display_idx == over {
        return None;
    }
    let remaining = if display_idx < over {
        display_idx
    } else {
        display_idx - 1
    };
    Some(if remaining < from {
        remaining
    } else {
        remaining + 1
    })
}

fn finish_reorder(context: &ReorderContext, from: usize, cx: &mut App) {
    let to = context.state.update(cx, |state, cx| {
        let to = state.over.unwrap_or(from);
        state.from = None;
        state.over = None;
        cx.notify();
        to
    });
    if to != from {
        (context.on_reorder)(cx, from, to);
    }
}

pub type OnSelectHandler = Rc<dyn Fn(&mut App, &Cuid) + 'static>;
pub type GetRowCountHandler = Rc<dyn Fn(&mut App, Option<TableSort>) -> usize + 'static>;
pub type GetRowHandler =
    Rc<dyn Fn(&mut App, usize, Option<TableSort>) -> Option<Arc<SongEntry>> + 'static>;
pub type QueueHandler = Rc<dyn Fn(&mut App, Cuid, usize, Option<TableSort>) + 'static>;

type RowMap = FxHashMap<usize, Entity<SongTableItem>>;

#[derive(Clone, Copy)]
pub struct SongTableLayout {
    pub number_width: f32,
    pub duration_width: f32,
    pub show_numbers: bool,
    pub show_album: bool,
    pub show_cover: bool,
    pub show_genre: bool,
    pub sort_method: Option<TableSort>,
}

#[derive(Clone)]
pub struct SongTableHandlers {
    pub get_row: GetRowHandler,
    pub on_select: Option<OnSelectHandler>,
    pub get_queue: Option<QueueHandler>,
    pub playlist: Option<PlaylistContext>,
    pub reorder: Option<ReorderContext>,
}

const MAX_CACHED_ROWS: usize = 500;
const KEEP_WINDOW: usize = 200;

fn prune_views(views: &Entity<RowMap>, render_counter: &Entity<usize>, idx: usize, cx: &mut App) {
    render_counter.update(cx, |c, _| *c = idx);
    if views.read(cx).len() > MAX_CACHED_ROWS {
        views.update(cx, |views, _| {
            let lo = idx.saturating_sub(KEEP_WINDOW);
            let hi = idx.saturating_add(KEEP_WINDOW);
            views.retain(|&k, _| k >= lo && k <= hi);
        });
    }
}

fn create_or_retrieve_view<F>(
    views: &Entity<RowMap>,
    idx: usize,
    create: F,
    cx: &mut App,
) -> Entity<SongTableItem>
where
    F: FnOnce(&mut App) -> Entity<SongTableItem>,
{
    if let Some(view) = views.read(cx).get(&idx) {
        return view.clone();
    }
    let view = create(cx);
    views.update(cx, |views, _| {
        views.insert(idx, view.clone());
    });
    view
}

#[derive(Clone)]
pub struct SongTableItem {
    on_select: Option<OnSelectHandler>,
    get_row: GetRowHandler,
    get_queue: Option<QueueHandler>,
    sort_method: Option<TableSort>,
    number_width: f32,
    duration_width: f32,
    show_numbers: bool,
    show_album: bool,
    show_cover: bool,
    show_genre: bool,
    row_index: usize,
    is_animating: bool,
    context_menu: Entity<ContextMenu>,
    playlist: Option<PlaylistContext>,
    reorder: Option<ReorderContext>,
    is_preview: bool,
}

impl SongTableItem {
    pub fn new(
        cx: &mut App,
        row_index: usize,
        layout: SongTableLayout,
        handlers: SongTableHandlers,
    ) -> Entity<Self> {
        cx.new(|cx| Self {
            on_select: handlers.on_select,
            get_row: handlers.get_row,
            get_queue: handlers.get_queue,
            sort_method: layout.sort_method,
            number_width: layout.number_width,
            duration_width: layout.duration_width,
            show_numbers: layout.show_numbers,
            show_album: layout.show_album,
            show_cover: layout.show_cover,
            show_genre: layout.show_genre,
            row_index,
            is_animating: false,
            context_menu: cx.new(|_| ContextMenu::new()),
            playlist: handlers.playlist,
            reorder: handlers.reorder,
            is_preview: false,
        })
    }
}

impl Render for SongTableItem {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let variables = *cx.global::<Variables>();
        let row_data = (self.get_row)(cx, self.row_index, self.sort_method);
        let row_data_for_select = row_data.clone();
        let on_select = self.on_select.clone();
        let get_queue = self.get_queue.clone();
        let sort_method = self.sort_method;
        let row_index = self.row_index;

        let element_id = ElementId::Name(format!("song-{}", self.row_index).into());
        let show_numbers = self.show_numbers;
        let show_album = self.show_album;
        let show_cover = self.show_cover;
        let show_genre = self.show_genre;
        let context_menu_entity = self.context_menu.clone();
        let row_hover = self.reorder.is_some();
        let is_preview = self.is_preview;

        let mut row = flex_row()
            .w_full()
            .id(element_id)
            .group("song-row")
            .items_center()
            .gap(px(variables.padding_8))
            .when(!row_hover && !is_preview, |div| {
                div.pb(px(variables.padding_16))
            })
            .when(row_hover, |div| div.hover(|s| s.bg(variables.element)))
            .when(is_preview, |div| div.bg(variables.element))
            .when_some(on_select, move |div, handler| {
                let row_data = row_data_for_select.clone();
                div.on_click(move |_, _, cx| {
                    if let Some(data) = &row_data {
                        handler(cx, &data.id);
                    }
                })
                .cursor_pointer()
            })
            .when_some(row_data.clone(), |div, data| {
                let song_id = data.id.clone();
                let entry_id = data.entry_id.clone();
                let ctx_menu = context_menu_entity.clone();
                let playlist = self.playlist.clone();
                div.on_mouse_down(MouseButton::Right, move |event, _window, cx| {
                    let playlist_id = playlist.as_ref().and_then(|p| p.borrow().clone());
                    let items = match playlist_id.and(entry_id.clone()) {
                        Some(entry_id) => {
                            song_in_playlist_context_menu_items(song_id.clone(), entry_id, cx)
                        }
                        None => song_context_menu_items(song_id.clone(), cx),
                    };
                    ctx_menu.update(cx, |menu, cx| {
                        menu.show(event.position, items, cx);
                    });
                })
            })
            .child(div().absolute().size_0().child(context_menu_entity));

        if let Some(data) = &row_data {
            if let Some(reorder) = self.reorder.clone().filter(|_| self.sort_method.is_none()) {
                let payload = SongDragPayload {
                    from_index: self.row_index,
                };
                let mut template = self.clone();
                template.reorder = None;
                template.is_preview = true;
                template.is_animating = false;
                row = row
                    .on_drag(
                        payload,
                        move |_payload: &SongDragPayload, _offset, _window, cx| {
                            let item = cx.new(|_| template.clone());
                            cx.new(|_| SongDragPreview {
                                item,
                                width: reorder.row_width.get(),
                                cache_view: reorder.cache_view,
                            })
                        },
                    )
                    .cursor_move();
            }

            let show_source = cx.global::<Database>().has_servers();
            let is_current = cx
                .global::<Queue>()
                .get_current_song()
                .is_some_and(|s| s.id == data.id);
            let is_playing = is_current && cx.global::<Playback>().get_playing();

            let visualizer_enabled_for_anim = cx.global::<Config>().get().appearance.visualizer;
            if is_playing && visualizer_enabled_for_anim && !self.is_animating {
                self.is_animating = true;

                cx.spawn_in(
                    window,
                    |view: WeakEntity<SongTableItem>, cx: &mut AsyncWindowContext| {
                        let mut cx = cx.clone();
                        async move {
                            loop {
                                cx.background_executor()
                                    .timer(std::time::Duration::from_secs_f32(1.0 / ANIMATION_FPS))
                                    .await;

                                let should_continue = view.update(
                                    &mut cx,
                                    |this: &mut SongTableItem, cx: &mut Context<SongTableItem>| {
                                        let still_playing = if let Some(data) =
                                            (this.get_row)(cx, this.row_index, this.sort_method)
                                        {
                                            cx.global::<Queue>()
                                                .get_current_song()
                                                .is_some_and(|s| s.id == data.id)
                                                && cx.global::<Playback>().get_playing()
                                        } else {
                                            false
                                        };

                                        if still_playing {
                                            cx.notify();
                                            true
                                        } else {
                                            this.is_animating = false;
                                            false
                                        }
                                    },
                                );

                                if should_continue.is_err() || !should_continue.unwrap() {
                                    break;
                                }
                            }
                        }
                    },
                )
                .detach();
            }

            let visualizer_enabled = cx.global::<Config>().get().appearance.visualizer;
            let spectrum = if is_playing && visualizer_enabled {
                cx.global::<Playback>().get_spectrum()
            } else {
                [0.1, 0.1, 0.1, 0.1]
            };

            for column in SongColumn::ALL {
                if matches!(column, SongColumn::Number) && !show_numbers {
                    continue;
                }
                if matches!(column, SongColumn::Album) && !show_album {
                    continue;
                }
                if matches!(column, SongColumn::Genre) && !show_genre {
                    continue;
                }
                if matches!(column, SongColumn::Source) && !show_source {
                    continue;
                }
                let size = if matches!(column, SongColumn::Number) && !show_cover {
                    ColumnSize::Fixed(COVER_SIZE)
                } else if matches!(column, SongColumn::Source) {
                    ColumnSize::Fixed(source_width(cx.global::<Database>()))
                } else {
                    column.size(self.number_width, self.duration_width)
                };
                let mut column_div = div();

                match size {
                    ColumnSize::Fixed(width) => {
                        column_div = column_div.w(px(width)).flex_shrink_0();
                    }
                    ColumnSize::Flex() => {
                        column_div = column_div.flex_1().min_w_0();
                    }
                }

                if matches!(column, SongColumn::Source) {
                    let db = cx.global::<Database>();
                    let origin = match &data.remote_only {
                        Some(source) => Origin::remote(db.source_tag(source, ServerKind::Apple)),
                        None => db.song_origin(&data.id),
                    };
                    row = row.child(column_div.flex().items_center().overflow_hidden().child(
                        source_badges(
                            format!("song-{}-source", self.row_index),
                            &origin,
                            &variables,
                        ),
                    ));
                    continue;
                }

                if matches!(column, SongColumn::Title) {
                    let image_size = COVER_SIZE;
                    let get_queue = get_queue.clone();
                    let row_data_play = row_data.clone();
                    let mut title_row = column_div
                        .flex()
                        .flex_row()
                        .gap(px(variables.padding_8))
                        .items_center();

                    if show_cover {
                        title_row = title_row.child(
                            div()
                                .id("cover")
                                .size(px(image_size))
                                .flex_shrink_0()
                                .bg(variables.element)
                                .relative()
                                .group("cover-container")
                                .when_some(data.cover_uri.clone(), |div, image| {
                                    let sized_image = format!(
                                        "{}?size={}",
                                        image,
                                        crate::ui::assets::bucket_size(image_size)
                                    );
                                    div.child(
                                        img(sized_image)
                                            .size(px(image_size))
                                            .object_fit(ObjectFit::Cover),
                                    )
                                })
                                .child(
                                    flex_row()
                                        .absolute()
                                        .inset_0()
                                        .gap(px(3.0))
                                        .p(px(5.0))
                                        .bg(black().opacity(0.5))
                                        .when(!is_current || !visualizer_enabled, |s| s.invisible())
                                        .group_hover("cover-container", |s| s.invisible())
                                        .children((0..4).map(|i| {
                                            let height_pct =
                                                (spectrum[i] * 100.0).clamp(10.0, 80.0);
                                            let height_px = 36.0 * (height_pct / 100.0);
                                            div().w(px(4.0)).h(px(height_px)).bg(variables.text)
                                        })),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .bg(black().opacity(0.5))
                                        .invisible()
                                        .group_hover("cover-container", |s| s.visible())
                                        .child(
                                            icon(icons::PLAY)
                                                .size(px(16.0))
                                                .text_color(variables.text),
                                        ),
                                )
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, {
                                    move |_event, _window, cx| {
                                        if let Some(data) = &row_data_play {
                                            play_row(
                                                cx,
                                                data,
                                                get_queue.as_ref(),
                                                row_index,
                                                sort_method,
                                            );
                                        }
                                    }
                                }),
                        );
                    }

                    column_div = title_row.child(
                        flex_col()
                            .id("title-and-artist")
                            .flex_1()
                            .min_w_0()
                            .items_start()
                            .child(
                                div()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_weight(FontWeight(500.0))
                                    .hover(|this| this.underline())
                                    .child(data.title.clone()),
                            )
                            .child(
                                div()
                                    .id(ElementId::Name(
                                        format!("song-{}-artist-wrap", self.row_index).into(),
                                    ))
                                    .w_full()
                                    .text_color(variables.text_secondary)
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(ArtistLine::new(
                                        format!("song-{}-artist", self.row_index),
                                        data.artist.clone(),
                                        data.artist_ranges.clone(),
                                    )),
                            ),
                    );
                } else if matches!(column, SongColumn::Album) {
                    let album =
                        SongAlbum::of(cx.global::<Database>(), &data.id, data.album_id.as_ref());
                    column_div = column_div.flex().flex_row().items_start().child(
                        div()
                            .id(ElementId::Name(
                                format!("song-{}-album", self.row_index).into(),
                            ))
                            .min_w_0()
                            .text_color(variables.text_secondary)
                            .when_some(album, |div, album| {
                                div.cursor_pointer().hover(|s| s.underline()).on_click(
                                    move |_event, window, cx| {
                                        album.clone().open(window, cx);
                                    },
                                )
                            })
                            .child(
                                div()
                                    .overflow_x_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(data.album.clone()),
                            ),
                    )
                } else if matches!(column, SongColumn::Number) {
                    let number_value: SharedString = data
                        .track_number
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| (self.row_index + 1).to_string())
                        .into();

                    if !show_cover {
                        let get_queue = get_queue.clone();
                        let row_data_play = row_data.clone();
                        let number_cell = div()
                            .id(ElementId::Name(
                                format!("song-number-{}", self.row_index).into(),
                            ))
                            .relative()
                            .group("number-cell")
                            .cursor_pointer()
                            .size(px(COVER_SIZE))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .p(px(variables.padding_8))
                            .child(
                                div()
                                    .text_color(variables.text_secondary)
                                    .when(is_current && visualizer_enabled, |s| s.invisible())
                                    .group_hover("number-cell", |s| s.invisible())
                                    .child(number_value),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(3.0))
                                    .when(!is_current || !visualizer_enabled, |s| s.invisible())
                                    .children((0..4).map(|i| {
                                        let height_pct = (spectrum[i] * 100.0).clamp(10.0, 80.0);
                                        let height_px = COVER_SIZE * (height_pct / 100.0);
                                        div().w(px(4.0)).h(px(height_px)).bg(variables.text)
                                    })),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .invisible()
                                    .when(!is_playing, |s| {
                                        s.group_hover("number-cell", |c| c.visible())
                                    })
                                    .child(
                                        icon(icons::PLAY).size(px(16.0)).text_color(variables.text),
                                    ),
                            )
                            .on_mouse_down(MouseButton::Left, move |_event, _window, cx| {
                                if let Some(data) = &row_data_play {
                                    play_row(cx, data, get_queue.as_ref(), row_index, sort_method);
                                }
                            });
                        row = row.child(number_cell);
                        continue;
                    } else {
                        column_div = column_div
                            .text_color(variables.text_secondary)
                            .text_ellipsis()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(3.0))
                                    .when(is_current && visualizer_enabled, |s| {
                                        s.child(div().flex().items_center().gap(px(3.0)).children(
                                            (0..4).map(|i| {
                                                let height_pct =
                                                    (spectrum[i] * 100.0).clamp(10.0, 80.0);
                                                let height_px = 14.0 * (height_pct / 100.0);
                                                div().w(px(3.0)).h(px(height_px)).bg(variables.text)
                                            }),
                                        ))
                                    })
                                    .when(!is_current || !visualizer_enabled, |s| {
                                        s.child(number_value)
                                    }),
                            );
                    }
                } else {
                    let value = data.get_column_value(column);
                    column_div = column_div
                        .text_color(variables.text_secondary)
                        .text_ellipsis()
                        .child(value);
                }

                row = row.child(column_div);
            }
        }

        if row_hover {
            div()
                .pb(px(variables.padding_16))
                .child(row)
                .into_any_element()
        } else {
            row.into_any_element()
        }
    }
}

pub enum SongTableEvent {
    NewRows,
    InvalidateRange(Range<usize>),
}

#[derive(Clone)]
pub struct SongTable {
    views: Entity<RowMap>,
    render_counter: Entity<usize>,
    row_count: usize,
    sort_method: Entity<Option<TableSort>>,
    on_select: Option<OnSelectHandler>,
    get_row_count: GetRowCountHandler,
    get_row: GetRowHandler,
    get_queue: Option<QueueHandler>,
    number_width: f32,
    duration_width: f32,
    show_numbers: bool,
    show_album: bool,
    show_cover: bool,
    show_genre: bool,
    scrollbar_inset: Pixels,
    scroll_handle: UniformListScrollHandle,
    playlist_context: Option<PlaylistContext>,
    reorder: Option<ReorderContext>,
    shift: Entity<ShiftAnimator>,
    content_width: Entity<f32>,
    visible_album: bool,
    visible_genre: bool,
}

impl EventEmitter<SongTableEvent> for SongTable {}

pub fn calculate_column_widths(item_count: usize) -> (f32, f32) {
    const CHAR_WIDTH: f32 = 8.5;
    let digit_count = if item_count == 0 {
        1
    } else {
        (item_count as f32).log10().floor() as usize + 1
    };
    let number_width = digit_count as f32 * CHAR_WIDTH;
    let duration_width = 6.0 * CHAR_WIDTH;
    (number_width, duration_width)
}

impl SongTable {
    pub fn new(
        cx: &mut App,
        get_row_count: GetRowCountHandler,
        get_row: GetRowHandler,
        get_queue: Option<QueueHandler>,
        on_select: Option<OnSelectHandler>,
        show_numbers: bool,
        show_album: bool,
        show_cover: bool,
        show_genre: bool,
        scrollbar_inset: Pixels,
    ) -> Entity<Self> {
        cx.new(|cx| {
            let views = cx.new(|_| FxHashMap::default());
            let render_counter = cx.new(|_| 0);
            let sort_method = cx.new(|_| None);
            let shift = cx.new(|_| ShiftAnimator::default());
            cx.observe(&shift, |_, _, cx| cx.notify()).detach();

            let content_width = cx.new(|_| f32::MAX);
            cx.observe(&content_width, |_, _, cx| cx.notify()).detach();

            let row_count = get_row_count(cx, None);
            let (number_width, duration_width) = calculate_column_widths(row_count);

            let get_row_count_clone = get_row_count.clone();
            cx.observe(&sort_method, move |this: &mut SongTable, sort, cx| {
                let sort_method = *sort.read(cx);
                let row_count = (this.get_row_count)(cx, sort_method);
                let should_reset_scroll = row_count < this.row_count;

                this.views.update(cx, |v, _| v.clear());
                this.render_counter.update(cx, |c, _| *c = 0);
                this.row_count = row_count;
                if should_reset_scroll {
                    this.scroll_handle.set_offset(point(px(0.0), px(0.0)));
                }

                cx.notify();
            })
            .detach();

            let get_row_count_for_event = get_row_count_clone;
            cx.subscribe_self(move |this, event: &SongTableEvent, cx| match event {
                SongTableEvent::NewRows => {
                    let sort_method = *this.sort_method.read(cx);
                    let row_count = get_row_count_for_event(cx, sort_method);
                    let should_reset_scroll = row_count < this.row_count;

                    this.views.update(cx, |v, _| v.clear());
                    this.render_counter.update(cx, |c, _| *c = 0);
                    this.row_count = row_count;
                    if should_reset_scroll {
                        this.scroll_handle.set_offset(point(px(0.0), px(0.0)));
                    }

                    cx.notify();
                }
                SongTableEvent::InvalidateRange(range) => {
                    let items: Vec<Entity<SongTableItem>> = this
                        .views
                        .read(cx)
                        .iter()
                        .filter_map(|(k, v)| {
                            if range.contains(k) {
                                Some(v.clone())
                            } else {
                                None
                            }
                        })
                        .collect();
                    for item in items {
                        item.update(cx, |_, cx| cx.notify());
                    }
                }
            })
            .detach();

            Self {
                views,
                render_counter,
                row_count,
                sort_method,
                on_select,
                get_row_count,
                get_row,
                get_queue,
                number_width,
                duration_width,
                show_numbers,
                show_album,
                show_cover,
                show_genre,
                scrollbar_inset,
                scroll_handle: UniformListScrollHandle::default(),
                playlist_context: None,
                reorder: None,
                shift,
                content_width,
                visible_album: show_album,
                visible_genre: show_genre,
            }
        })
    }

    pub fn set_playlist_context(&mut self, context: PlaylistContext) {
        self.playlist_context = Some(context);
    }

    pub fn set_reorder(
        &mut self,
        cache_view: AppView,
        on_reorder: ReorderHandler,
        cx: &mut Context<Self>,
    ) {
        let state = cx.new(|_| ReorderState::default());
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        self.reorder = Some(ReorderContext {
            state,
            on_reorder,
            row_width: Rc::new(std::cell::Cell::new(px(0.0))),
            cache_view,
        });
        self.views.update(cx, |views, _| views.clear());
        cx.notify();
    }
}

impl Render for SongTable {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        cx.global::<PageScroll>()
            .clone()
            .claim(self.scroll_handle.clone(), window);
        let variables = *cx.global::<Variables>();
        let sort_method = *self.sort_method.read(cx);
        let views_model = self.views.clone();
        let render_counter = self.render_counter.clone();
        let handler = self.on_select.clone();
        let get_row = self.get_row.clone();
        let get_queue = self.get_queue.clone();
        let playlist_context = self.playlist_context.clone();
        let reorder = self.reorder.clone().filter(|_| sort_method.is_none());
        let reorder_for_reset = reorder.clone();
        let shift = self.shift.clone();
        let number_width = self.number_width;
        let duration_width = self.duration_width;
        let show_numbers = self.show_numbers;
        let show_cover = self.show_cover;
        let content_width = *self.content_width.read(cx);
        let show_album = self.show_album && content_width >= ALBUM_HIDE_WIDTH;
        let show_genre = self.show_genre && content_width >= GENRE_HIDE_WIDTH;
        if show_album != self.visible_album || show_genre != self.visible_genre {
            self.visible_album = show_album;
            self.visible_genre = show_genre;
            self.views.update(cx, |v, _| v.clear());
            self.render_counter.update(cx, |c, _| *c = 0);
        }
        let row_count = self.row_count;
        let scrollbar_inset = self.scrollbar_inset;
        let content_width_entity = self.content_width.clone();

        let mut header = flex_row()
            .w_full()
            .gap(px(variables.padding_8))
            .pb(px(variables.padding_8))
            .text_color(variables.text_secondary)
            .border_b_1()
            .border_color(variables.element);

        for (i, column) in SongColumn::ALL.iter().enumerate() {
            let column_id = *column;
            if matches!(column_id, SongColumn::Number) && !show_numbers {
                continue;
            }
            if matches!(column_id, SongColumn::Album) && !show_album {
                continue;
            }
            if matches!(column_id, SongColumn::Genre) && !show_genre {
                continue;
            }
            if matches!(column_id, SongColumn::Source) && !cx.global::<Database>().has_servers() {
                continue;
            }
            let size = if matches!(column_id, SongColumn::Number) && !show_cover {
                ColumnSize::Fixed(COVER_SIZE)
            } else if matches!(column_id, SongColumn::Source) {
                ColumnSize::Fixed(source_width(cx.global::<Database>()))
            } else {
                column.size(number_width, duration_width)
            };
            let is_sortable = !matches!(column_id, SongColumn::Number | SongColumn::Source);
            let number_no_cover = matches!(column_id, SongColumn::Number) && !show_cover;

            let mut header_col = flex_row()
                .id(ElementId::Name(format!("header-col-{}", i).into()))
                .gap(px(variables.padding_8))
                .items_center()
                .when(number_no_cover, |this| this.justify_center())
                .when(is_sortable, |div| div.cursor_pointer());

            match size {
                ColumnSize::Fixed(width) => {
                    header_col = header_col.w(px(width)).flex_shrink_0();
                }
                ColumnSize::Flex() => {
                    header_col = header_col.flex_1().min_w_0();
                }
            }

            let is_sorted =
                is_sortable && sort_method.as_ref().is_some_and(|m| m.column == column_id);

            header_col = header_col.when(is_sorted, |div| div.text_color(variables.text));

            if matches!(column_id, SongColumn::Duration) {
                header_col = header_col
                    .child(icon(icons::DURATION).when(is_sorted, |i| i.text_color(variables.text)));
            } else {
                header_col = header_col.child(SharedString::new_static(column_id.name()));
            }

            header_col = header_col.when(is_sortable, |this| {
                this.when_some(sort_method.as_ref(), |this, method| {
                    this.when(method.column == column_id, |this| {
                        let arrow_icon = if method.ascending {
                            icon(icons::ARROW_UP)
                        } else {
                            icon(icons::ARROW_DOWN)
                        };
                        this.child(arrow_icon.text_color(variables.text))
                    })
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sort_method.update(cx, move |this, cx| {
                        if let Some(method) = this.as_mut() {
                            if method.column == column_id {
                                if method.ascending {
                                    method.ascending = false;
                                } else {
                                    *this = None;
                                }
                            } else {
                                *this = Some(TableSort {
                                    column: column_id,
                                    ascending: true,
                                });
                            }
                        } else {
                            *this = Some(TableSort {
                                column: column_id,
                                ascending: true,
                            });
                        }
                        cx.notify();
                    })
                }))
            });

            header = header.child(header_col);
        }

        let width_tracker = reorder_for_reset.as_ref().map(|c| c.row_width.clone());
        let scroll_handle = self.scroll_handle.clone();
        let padding_top: f32 = variables.padding_16;
        let list_reorder = reorder_for_reset.clone();
        let list_scroll_handle = scroll_handle.clone();
        let list = div()
            .flex_1()
            .size_full()
            .min_h_0()
            .relative()
            .id("song-table-view")
            .gap(px(variables.padding_16))
            .when_some(list_reorder, |this, context| {
                this.on_drag_move(move |e: &DragMoveEvent<SongDragPayload>, _window, cx| {
                    if row_count == 0 {
                        return;
                    }
                    let scroll_offset = list_scroll_handle.offset();
                    let rel_y = e.event.position.y - e.bounds.top() - scroll_offset.y
                        - px(padding_top);
                    let ratio: f32 = rel_y / px(ROW_PITCH);
                    let idx = ratio.floor().clamp(0.0, (row_count - 1) as f32) as usize;
                    let from = e.drag(cx).from_index;
                    context.state.update(cx, |state, cx| {
                        if state.over != Some(idx) || state.from != Some(from) {
                            state.from = Some(from);
                            state.over = Some(idx);
                            cx.notify();
                        }
                    });
                })
            })
            .when(row_count > 0, |this| {
                this.child(
                    div().size_full().child(
                        uniform_list(
                            ElementId::Name("song-table-list".into()),
                            row_count,
                            move |range, window, cx| {
                                let drag = reorder.as_ref().and_then(|context| {
                                    let state = context.state.read(cx);
                                    state.from.filter(|from| *from < row_count).map(|from| {
                                        let over = state.over.unwrap_or(from).min(row_count - 1);
                                        (from, over)
                                    })
                                });
                                let slot_height = px(ROW_PITCH);
                                if drag.is_none() {
                                    shift.update(cx, |shift, _| shift.clear());
                                }

                                let visible: Vec<Cuid> = range
                                    .clone()
                                    .filter_map(|idx| {
                                        get_row(cx, idx, sort_method).map(|entry| entry.id.clone())
                                    })
                                    .collect();
                                let forward = priority::scroll_forward(range.start);
                                let mut row_id = |idx: usize| {
                                    get_row(cx, idx, sort_method).map(|entry| entry.id.clone())
                                };
                                let before: Vec<Cuid> = (0..range.start)
                                    .rev()
                                    .take(64)
                                    .filter_map(&mut row_id)
                                    .collect();
                                let after: Vec<Cuid> = (range.end..row_count)
                                    .take(64)
                                    .filter_map(&mut row_id)
                                    .collect();
                                priority::set_visible_songs(
                                    visible,
                                    priority::outward(before, after, forward),
                                );

                                let items = range
                                    .map(|display_idx| {
                                        prune_views(&views_model, &render_counter, display_idx, cx);

                                        let source = match drag {
                                            Some((from, over)) => {
                                                display_source(display_idx, from, over)
                                            }
                                            None => Some(display_idx),
                                        };

                                        let content = match source {
                                            Some(idx) => {
                                                let get_queue_clone = get_queue.clone();
                                                let playlist_clone = playlist_context.clone();
                                                let reorder_clone = reorder.clone();
                                                create_or_retrieve_view(
                                                    &views_model,
                                                    idx,
                                                    |cx| {
                                                        SongTableItem::new(
                                                            cx,
                                                            idx,
                                                            SongTableLayout {
                                                                number_width,
                                                                duration_width,
                                                                show_numbers,
                                                                show_album,
                                                                show_cover,
                                                                show_genre,
                                                                sort_method,
                                                            },
                                                            SongTableHandlers {
                                                                get_row: get_row.clone(),
                                                                on_select: handler.clone(),
                                                                get_queue: get_queue_clone,
                                                                playlist: playlist_clone,
                                                                reorder: reorder_clone,
                                                            },
                                                        )
                                                    },
                                                    cx,
                                                )
                                                .into_any_element()
                                            }
                                            None => div().w_full().h(slot_height).into_any_element(),
                                        };

                                        let Some(context) = reorder.clone() else {
                                            return content;
                                        };
                                        let drop_context = context.clone();
                                        let shift_offset = match source {
                                            Some(idx) => shift.update(cx, |shift, _| {
                                                shift.offset(idx, display_idx as f32 * ROW_PITCH)
                                            }),
                                            None => 0.0,
                                        };

                                        div()
                                            .id(ElementId::Name(
                                                format!("song-row-wrap-{display_idx}").into(),
                                            ))
                                            .w_full()
                                            .on_drag_move(
                                                move |e: &DragMoveEvent<SongDragPayload>,
                                                      _window,
                                                      cx| {
                                                    if !e.bounds.contains(&e.event.position) {
                                                        return;
                                                    }
                                                    let from = e.drag(cx).from_index;
                                                    context.state.update(cx, |state, cx| {
                                                        if state.over != Some(display_idx)
                                                            || state.from != Some(from)
                                                        {
                                                            state.from = Some(from);
                                                            state.over = Some(display_idx);
                                                            cx.notify();
                                                        }
                                                    });
                                                },
                                            )
                                            .on_drop(move |payload: &SongDragPayload, _window, cx| {
                                                finish_reorder(&drop_context, payload.from_index, cx);
                                            })
                                            .child(
                                                div()
                                                    .relative()
                                                    .top(px(shift_offset))
                                                    .child(content),
                                            )
                                            .into_any_element()
                                    })
                                    .collect::<Vec<_>>();
                                drive_shift(&shift, window, cx);
                                items
                            },
                        )
                        .track_scroll(&scroll_handle)
                        .size_full()
                        .pt(px(variables.padding_16))
                        .pb(px(variables.padding_24 - variables.padding_16)),
                    ),
                )
                .when_some(width_tracker, |this, cell| {
                    this.child(
                        canvas(move |bounds, _, _| cell.set(bounds.size.width), |_, _, _, _| {})
                            .absolute()
                            .size_full(),
                    )
                })
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .right(-scrollbar_inset)
                        .bottom_0()
                        .left_0()
                        .child(Scrollbar::new(&self.scroll_handle).axis(ScrollbarAxis::Vertical)),
                )
            })
            .smooth_scroll(&self.scroll_handle);

        let reset_up = reorder_for_reset.clone();
        let reset_out = reorder_for_reset;
        let reset = |context: &ReorderContext, cx: &mut App| {
            let from = context.state.read(cx).from;
            if let Some(from) = from {
                finish_reorder(context, from, cx);
            }
        };

        div()
            .h_full()
            .w_full()
            .min_h_0()
            .relative()
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                if let Some(context) = &reset_up {
                    reset(context, cx);
                }
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                if let Some(context) = &reset_out {
                    reset(context, cx);
                }
            })
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let width = f32::from(bounds.size.width);
                        content_width_entity.update(cx, |current, cx| {
                            if (*current - width).abs() > 0.5 {
                                *current = width;
                                cx.notify();
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(div().h_full().w_full().flex_col().child(header).child(list))
    }
}
