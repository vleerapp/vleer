use anyhow::Context as _;
use gpui::{prelude::FluentBuilder, *};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tracing::warn;

use crate::{
    data::{
        catalog::{self, ArtistPage, Catalog, Item, Track},
        db::{Database, title_letters},
        models::{
            AlbumListItem, ArtistListItem, BadgeIcon, Cuid, ItemKind, Origin, PlaylistListItem,
            ServerKind, Song, SourceBadge,
        },
    },
    media::playback::report_unavailable,
    ui::{
        assets::remote_cover_uri,
        components::{
            button::Button,
            card::{
                CARD_GRID_GAP, Card, album_card, card_columns, card_spacer, content_width,
                dedupe_badges, lift_apple_badge,
            },
            context_menu::{ContextMenu, LibraryDataChanged, catalog_context_menu_items},
            cover::{cover, release_row},
            div::{flex_col, flex_row},
            icons::{self, source_suffix},
            nav::{open_artist_named, open_catalog, open_search},
            progress_bar::PageLoad,
            scrollbar::ScrollableElement,
            song_table::{
                GetRowCountHandler, GetRowHandler, SongEntry, SongSorter, SongTable,
                SongTableEvent, SongTableHandlers, SongTableItem, SongTableLayout,
                calculate_column_widths, format_duration, is_playable, join_artists,
                queue_after_handler, queue_sorted_handler, song_entry_from_song,
            },
        },
        core_glue::{play_catalog_item, play_song_ids_now, play_song_ids_shuffled},
        layout::library::Search,
        variables::Variables,
        views::{
            ActiveView, AppView, SelectedCatalog,
            album::total_duration_string,
            artist::{counted, hero},
            artists::artist_tile,
            home::catalog_menu_tile,
            playlists::playlist_tile,
        },
    },
};

const COVER_SIZE: f32 = 220.0;
const SEARCH_DELAY: Duration = Duration::from_millis(300);
const SEARCH_SONGS: &str = "search-songs";
const TOP_SONGS: &str = "top-songs";
const LIBRARY_MATCHES: i64 = 80;
const OWNED_SONGS: usize = 8;
const REMOTE_SONGS: usize = 10;

#[derive(Clone)]
enum Owned {
    Album(AlbumListItem),
    Artist(ArtistListItem),
    Playlist(PlaylistListItem),
}

#[derive(Clone)]
struct Tile {
    owned: Owned,
    badges: Vec<SourceBadge>,
}

impl Tile {
    fn id(&self) -> &Cuid {
        match &self.owned {
            Owned::Album(album) => &album.id,
            Owned::Artist(artist) => &artist.id,
            Owned::Playlist(playlist) => &playlist.id,
        }
    }

    fn kind(&self) -> ItemKind {
        match &self.owned {
            Owned::Album(_) => ItemKind::Album,
            Owned::Artist(_) => ItemKind::Artist,
            Owned::Playlist(_) => ItemKind::Playlist,
        }
    }

    fn words(&self) -> String {
        match &self.owned {
            Owned::Album(album) => format!(
                "{} {}",
                album.title,
                album.artist_name.as_deref().unwrap_or_default()
            ),
            Owned::Artist(artist) => artist.name.clone(),
            Owned::Playlist(playlist) => playlist.name.clone(),
        }
    }
}

#[derive(Default)]
struct SearchPage {
    owned: Vec<Tile>,
    remote: Vec<Item>,
    remote_badges: Vec<SourceBadge>,
}

pub(super) fn apple_badge(db: &Database) -> Option<SourceBadge> {
    db.apple_tag().map(|tag| SourceBadge::server(&tag))
}

pub(super) fn origin_badges(db: &Database, kind: ItemKind, id: &Cuid) -> Vec<SourceBadge> {
    match kind {
        ItemKind::Album => db.album_origin(id).badges(),
        ItemKind::Artist => db.artist_origin(id).badges(),
        ItemKind::Playlist => db.playlist_origin(id).badges(),
        ItemKind::Song => db.song_origin(id).badges(),
    }
}

pub(super) fn with_apple_badge(db: &Database, badges: Vec<SourceBadge>) -> Vec<SourceBadge> {
    match apple_badge(db) {
        Some(apple) => dedupe_badges(badges.into_iter().chain(std::iter::once(apple)).collect()),
        None => badges,
    }
}

pub(super) fn catalog_item_badges(db: &Database, items: &[Item]) -> Vec<Vec<SourceBadge>> {
    let matches = catalog::library_matches(db, items).unwrap_or_default();
    let singles = catalog::library_singles(db, items).unwrap_or_default();
    items
        .iter()
        .zip(matches)
        .zip(singles)
        .map(|((item, matched), single)| {
            let badges = match (matched, single) {
                (Some(id), _) => origin_badges(db, item.kind, &id),
                (None, Some(song)) => origin_badges(db, ItemKind::Song, &song),
                (None, None) => Vec::new(),
            };
            with_apple_badge(db, badges)
        })
        .collect()
}

pub(super) fn with_song_badges(
    db: &Database,
    badges: &[SourceBadge],
    songs: Option<&Vec<Arc<SongEntry>>>,
) -> Vec<SourceBadge> {
    let songs = songs
        .into_iter()
        .flatten()
        .flat_map(|song| origin_badges(db, ItemKind::Song, &song.id));
    let (apple, mut all): (Vec<_>, Vec<_>) = badges
        .iter()
        .cloned()
        .chain(songs)
        .partition(|badge| badge.icon == BadgeIcon::Apple);
    all.extend(apple);
    dedupe_badges(all)
}

fn tile(db: &Database, kind: ItemKind, id: &Cuid) -> Option<Tile> {
    let owned = match kind {
        ItemKind::Album => Owned::Album(db.get_album_item(id).ok().flatten()?),
        ItemKind::Artist => {
            let artist = db.get_artist(id).ok().flatten()?;
            Owned::Artist(ArtistListItem {
                id: artist.id,
                name: artist.name,
                image_id: artist.image_id,
            })
        }
        ItemKind::Playlist => {
            let playlist = db.get_playlist(id).ok().flatten()?;
            let songs = db.get_playlist_songs(id).ok()?;
            Owned::Playlist(PlaylistListItem {
                id: playlist.id,
                name: playlist.name,
                image_id: playlist.image_id,
                song_count: songs.len() as i64,
            })
        }
        ItemKind::Song => return None,
    };
    Some(Tile {
        owned,
        badges: origin_badges(db, kind, id),
    })
}

fn search_page(
    db: &Database,
    query: &str,
    found: &[Item],
    source: &SharedString,
) -> (SearchPage, Vec<Arc<SongEntry>>) {
    let words: Vec<String> = query.split_whitespace().map(title_letters).collect();
    let fits = |text: &str| {
        let text = title_letters(text);
        words.iter().all(|word| text.contains(word.as_str()))
    };

    let mut page = SearchPage::default();
    let mut song_ids = Vec::new();
    let rows = db.search(query, LIBRARY_MATCHES).unwrap_or_else(|e| {
        warn!("library search failed: {e:#}");
        Vec::new()
    });
    for row in rows {
        let kind = match row.item_type.as_str() {
            "Song" => {
                song_ids.push(row.id);
                continue;
            }
            "Album" => ItemKind::Album,
            "Artist" => ItemKind::Artist,
            "Playlist" => ItemKind::Playlist,
            _ => continue,
        };
        if let Some(tile) = tile(db, kind, &row.id)
            && fits(&tile.words())
        {
            page.owned.push(tile);
        }
    }
    let mut by_id: HashMap<Cuid, Song> = db
        .get_songs_by_ids(&song_ids)
        .unwrap_or_default()
        .into_iter()
        .map(|song| (song.id.clone(), song))
        .collect();
    let mut songs: Vec<Arc<SongEntry>> = song_ids
        .iter()
        .filter_map(|id| by_id.remove(id))
        .filter(|song| fits(&format!("{} {}", song.title, song.artists.join(" "))))
        .take(OWNED_SONGS)
        .map(|song| song_entry_from_song(&song))
        .collect();

    let matches = catalog::library_matches(db, found).unwrap_or_else(|e| {
        warn!("could not compare with the library: {e:#}");
        vec![None; found.len()]
    });
    let mut remote_songs = Vec::new();
    for (item, id) in found.iter().zip(matches) {
        match (item.kind, id) {
            (ItemKind::Song, Some(id)) => {
                if !songs.iter().any(|song| song.id == id) {
                    songs.extend(song_rows(db, std::slice::from_ref(item), source));
                }
            }
            (ItemKind::Song, None) => remote_songs.push(remote_entry(db, item, source)),
            (kind, Some(id)) if kind != ItemKind::Playlist => {
                if let Some(existing) = page.owned.iter_mut().find(|tile| *tile.id() == id) {
                    existing.badges = with_apple_badge(db, existing.badges.clone());
                } else if let Some(mut found_tile) = tile(db, kind, &id) {
                    found_tile.badges = with_apple_badge(db, found_tile.badges);
                    page.owned.push(found_tile);
                }
            }
            _ => page.remote.push(item.clone()),
        }
    }
    let recording = |song: &SongEntry| {
        (
            title_letters(&song.title),
            title_letters(&song.artist),
            song.duration.clone(),
        )
    };
    let mut seen: HashSet<_> = songs.iter().map(|song| recording(song)).collect();
    songs.extend(
        remote_songs
            .into_iter()
            .filter(|song| seen.insert(recording(song)))
            .take(REMOTE_SONGS),
    );
    page.remote_badges = apple_badge(db).into_iter().collect();
    (page, songs)
}

impl SearchPage {
    fn is_empty(&self) -> bool {
        self.owned.is_empty() && self.remote.is_empty()
    }
}

fn owned_card(tile: &Tile, context_menu: Entity<ContextMenu>) -> Card {
    let id = format!("search-owned-{}", tile.id());
    match &tile.owned {
        Owned::Album(album) => album_card(id, album, context_menu),
        Owned::Artist(artist) => artist_tile(id, artist, Vec::new(), context_menu),
        Owned::Playlist(playlist) => playlist_tile(id, playlist, Vec::new(), context_menu),
    }
}

fn lifted(cards: Vec<(Vec<SourceBadge>, Card)>) -> (Option<SourceBadge>, Vec<Card>) {
    let (mut badges, cards): (Vec<_>, Vec<_>) = cards.into_iter().unzip();
    let title = lift_apple_badge(&mut badges);
    let cards = cards
        .into_iter()
        .zip(badges)
        .map(|(card, badges)| card.badges(badges))
        .collect();
    (title, cards)
}

fn grid(cards: Vec<Card>, columns: usize) -> Div {
    let mut cards = cards.into_iter().peekable();
    let mut rows = Vec::new();
    while cards.peek().is_some() {
        let row: Vec<Card> = cards.by_ref().take(columns).collect();
        let spacers = columns - row.len();
        rows.push(
            flex_row()
                .items_start()
                .w_full()
                .gap(px(CARD_GRID_GAP))
                .children(row)
                .children((0..spacers).map(|_| card_spacer())),
        );
    }
    flex_col().w_full().gap(px(CARD_GRID_GAP)).children(rows)
}

type SongCache = Rc<RefCell<Vec<Arc<SongEntry>>>>;

enum Listing {
    Loading,
    Failed,

    Ready(Arc<Vec<Item>>),
}

pub struct CatalogView {
    view: AppView,
    item: Option<Item>,
    source: SharedString,
    listing: Listing,
    songs_cache: SongCache,
    table: Entity<SongTable>,
    expanded: HashSet<String>,
    release_tracks: HashMap<String, Arc<Vec<Item>>>,
    release_rows: HashMap<String, Vec<Entity<SongTableItem>>>,
    load_task: Option<Task<()>>,
    track_tasks: HashMap<String, Task<()>>,
    match_task: Option<Task<()>>,
    release_entries: HashMap<String, Vec<Arc<SongEntry>>>,
    page: Option<Arc<ArtistPage>>,
    query: String,
    found: Arc<Vec<Item>>,
    results: SearchPage,

    shown_query: String,
    release_badges: Vec<Vec<SourceBadge>>,
    context_menu: Entity<ContextMenu>,
}

fn remote_entry(db: &Database, item: &Item, source: &SharedString) -> Arc<SongEntry> {
    let mut artists: Vec<String> = item
        .artists
        .iter()
        .map(|artist| artist.title.clone())
        .collect();
    if artists.is_empty() && !item.artist.is_empty() {
        artists.push(item.artist.clone());
    }
    let (artist, artist_ranges) = join_artists(&artists);
    Arc::new(SongEntry {
        id: catalog::hold(db, item),
        title: item.title.clone(),
        artist,
        artist_ranges,
        album: item.album.clone().unwrap_or_default(),
        album_id: None,
        duration: format_duration(item.duration_ms as i32),
        cover_uri: item.artwork.as_deref().and_then(remote_cover_uri),
        track_number: item.track_number.and_then(|n| i32::try_from(n).ok()),
        genre: String::new(),
        entry_id: None,
        remote_only: Some(source.clone()),
    })
}

pub(super) fn track_entries(
    db: &Database,
    tracks: &[Track],
    source: &SharedString,
) -> Vec<Arc<SongEntry>> {
    tracks
        .iter()
        .map(|track| match track {
            Track::Owned { song, .. } => song_entry_from_song(song),
            Track::Catalog(item) => remote_entry(db, item, source),
        })
        .collect()
}

pub(super) fn song_rows(
    db: &Database,
    items: &[Item],
    source: &SharedString,
) -> Vec<Arc<SongEntry>> {
    let matches = catalog::library_matches(db, items).unwrap_or_else(|e| {
        warn!("could not compare with the library: {e:#}");
        vec![None; items.len()]
    });
    let ids: Vec<Cuid> = matches.iter().flatten().cloned().collect();
    let songs: HashMap<Cuid, Song> = db
        .get_songs_by_ids(&ids)
        .unwrap_or_default()
        .into_iter()
        .map(|song| (song.id.clone(), song))
        .collect();

    let found: Vec<(Cuid, String)> = items
        .iter()
        .zip(&matches)
        .filter_map(|(item, id)| Some((id.clone()?, item.id.clone())))
        .collect();
    catalog::remember_matches(db, &found);

    items
        .iter()
        .zip(matches)
        .map(|(item, id)| match id.and_then(|id| songs.get(&id)) {
            Some(song) => {
                let mut entry = (*song_entry_from_song(song)).clone();
                entry.album = item.album.clone().unwrap_or_default();
                entry.track_number = item.track_number.and_then(|n| i32::try_from(n).ok());
                Arc::new(entry)
            }
            None => remote_entry(db, item, source),
        })
        .collect()
}

pub(super) fn same_song_rows(a: &[Arc<SongEntry>], b: &[Arc<SongEntry>]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.id == b.id
                && a.title == b.title
                && a.artist == b.artist
                && a.album == b.album
                && a.album_id == b.album_id
                && a.duration == b.duration
                && a.cover_uri == b.cover_uri
                && a.track_number == b.track_number
                && a.genre == b.genre
                && a.entry_id == b.entry_id
                && a.remote_only == b.remote_only
        })
}

pub(super) fn track_items(
    cx: &mut App,
    rows: Vec<Arc<SongEntry>>,
    show_cover: bool,
) -> Vec<Entity<SongTableItem>> {
    let rows = Rc::new(rows);
    let (number_width, duration_width) = calculate_column_widths(rows.len());
    (0..rows.len())
        .map(|index| {
            let get_row_rows = rows.clone();
            SongTableItem::new(
                cx,
                index,
                SongTableLayout {
                    number_width,
                    duration_width,
                    show_numbers: !show_cover,
                    show_album: false,
                    show_cover,
                    show_genre: false,
                    sort_method: None,
                },
                SongTableHandlers {
                    get_row: Rc::new(move |_cx, idx, _sort| get_row_rows.get(idx).cloned()),
                    on_select: None,
                    get_queue: Some(queue_after_handler(rows.clone())),
                    playlist: None,
                    reorder: None,
                },
            )
        })
        .collect()
}

pub(super) fn section(title: &str, body: impl IntoElement, variables: &Variables) -> Div {
    section_badged(title, None, body, variables)
}

pub(super) fn section_badged(
    title: &str,
    badge: Option<SourceBadge>,
    body: impl IntoElement,
    variables: &Variables,
) -> Div {
    flex_col()
        .w_full()
        .gap(px(variables.padding_16))
        .child(
            flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(variables.padding_16))
                .child(
                    div()
                        .font_weight(FontWeight(600.0))
                        .text_size(px(18.0))
                        .child(title.to_string()),
                )
                .children(badge.map(|badge| icons::source_badge(&badge, variables))),
        )
        .child(body)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn badged_grid(
    title: &str,
    id: &str,
    items: &[Item],
    columns: usize,
    rows: usize,
    context_menu: &Entity<ContextMenu>,
    variables: &Variables,
    cx: &App,
) -> Div {
    let columns = columns.max(1);
    let shown = &items[..items.len().min(columns * rows)];
    let mut badges = catalog_item_badges(cx.global::<Database>(), shown);
    let apple = lift_apple_badge(&mut badges);
    let grid =
        flex_col()
            .w_full()
            .gap(px(CARD_GRID_GAP))
            .children(shown.chunks(columns).enumerate().map(|(row, chunk)| {
                flex_row()
                    .items_start()
                    .w_full()
                    .gap(px(CARD_GRID_GAP))
                    .children(chunk.iter().enumerate().map(|(position, item)| {
                        catalog_menu_tile(
                            format!("{id}-{row}-{position}"),
                            item,
                            context_menu.clone(),
                        )
                        .badges(
                            badges
                                .get(row * columns + position)
                                .cloned()
                                .unwrap_or_default(),
                        )
                    }))
                    .children((chunk.len()..columns).map(|_| card_spacer()))
            }));
    section_badged(title, apple, grid, variables)
}

pub(super) fn grid_columns(window: &Window, cx: &App) -> usize {
    card_columns(Some(content_width(window, cx)))
}

pub(super) fn song_list(rows: Option<&Vec<Entity<SongTableItem>>>) -> Div {
    flex_col().w_full().children(
        rows.into_iter()
            .flatten()
            .cloned()
            .map(IntoElement::into_any_element),
    )
}

fn of_kind(items: &[Item], kind: ItemKind) -> Vec<Item> {
    items
        .iter()
        .filter(|item| item.kind == kind)
        .cloned()
        .collect()
}

fn library_ids(rows: &[Arc<SongEntry>]) -> Vec<Cuid> {
    rows.iter()
        .filter(|row| is_playable(row))
        .map(|row| row.id.clone())
        .collect()
}

impl CatalogView {
    pub fn new(view: AppView, cx: &mut Context<Self>) -> Self {
        let songs_cache: SongCache = Rc::new(RefCell::new(Vec::new()));
        let sorter = SongSorter::new(songs_cache.clone());

        let get_row_count: GetRowCountHandler = {
            let cache = songs_cache.clone();
            Rc::new(move |_cx, _sort| cache.borrow().len())
        };
        let get_row: GetRowHandler = {
            let sorter = sorter.clone();
            Rc::new(move |_cx, idx, sort| sorter.with_rows(sort, |rows| rows.get(idx).cloned()))
        };
        let is_playlist = view == AppView::CatalogPlaylist;
        let table = SongTable::new(
            cx,
            get_row_count,
            get_row,
            Some(queue_sorted_handler(sorter)),
            None,
            !is_playlist,
            is_playlist,
            is_playlist,
            false,
            px(0.0),
        );

        cx.observe_global::<ActiveView>(|this, cx| {
            if cx.global::<ActiveView>().0 != this.view {
                if this.view == AppView::CatalogSearch && cx.global::<Search>().reveal {
                    cx.update_global::<Search, _>(|search, _| search.reveal = false);
                }
                return;
            }
            if this.view == AppView::CatalogSearch {
                this.search(cx);
                return;
            }
            let item = cx.global::<SelectedCatalog>().0.clone();
            if item != this.item || matches!(this.listing, Listing::Failed) {
                this.item = item;
                this.load(cx);
            }
        })
        .detach();

        cx.observe_global::<Search>(|this, cx| {
            if this.view == AppView::CatalogSearch
                && (cx.global::<Search>().reveal || cx.global::<ActiveView>().0 == this.view)
            {
                this.search(cx);
                this.reveal(cx);
            }
        })
        .detach();

        cx.observe_global::<LibraryDataChanged>(|this, cx| {
            this.match_library(cx);
        })
        .detach();

        Self {
            view,
            item: None,
            source: SharedString::default(),
            listing: Listing::Loading,
            songs_cache,
            table,
            expanded: HashSet::new(),
            release_tracks: HashMap::new(),
            release_rows: HashMap::new(),
            load_task: None,
            track_tasks: HashMap::new(),
            match_task: None,
            release_entries: HashMap::new(),
            page: None,
            query: String::new(),
            found: Arc::default(),
            results: SearchPage::default(),
            shown_query: String::new(),
            release_badges: Vec::new(),
            context_menu: cx.new(|_| ContextMenu::new()),
        }
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let query = cx.global::<Search>().query.trim().to_string();
        if query == self.query && !matches!(self.listing, Listing::Failed) {
            return;
        }
        self.query = query;
        self.load(cx);
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if self.view == AppView::CatalogSearch {
            self.load_search(cx);
            return;
        }
        self.listing = Listing::Loading;
        self.expanded.clear();
        self.release_tracks.clear();
        self.release_rows.clear();
        self.track_tasks.clear();
        self.match_task = None;
        self.page = None;
        self.release_badges.clear();
        self.songs_cache.borrow_mut().clear();
        self.table
            .update(cx, |_, cx| cx.emit(SongTableEvent::NewRows));
        cx.notify();

        let Some(item) = self.item.clone() else {
            self.load_task = None;
            return;
        };
        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();
        self.match_library(cx);
        let loading = PageLoad::start(self.view);

        self.load_task = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
            let loaded = bg
                .spawn(async move {
                    let Some(server) = catalog::source(&db)? else {
                        anyhow::bail!("the source was removed");
                    };
                    let mut item = item;
                    let loaded = catalog::request(&db, &server, |catalog: &dyn Catalog| {
                        if item.kind == ItemKind::Album && item.id.is_empty() {
                            item = catalog
                                .find_album(&item.title, &item.artist, &[])?
                                .context("no such album")?;
                        }
                        if item.kind == ItemKind::Artist {
                            let page = match item.id.as_str() {
                                "" => {
                                    let found = catalog.find_artist(&item.title, &[], &[])?;
                                    let found = found.context("no such artist")?;
                                    let mut page = catalog.artist(&found.id)?;
                                    page.artwork = page.artwork.or(found.artwork);
                                    page
                                }
                                id => catalog.artist(id)?,
                            };
                            Ok((page.releases.clone(), Some(page)))
                        } else {
                            Ok((catalog.tracks(item.kind, &item.id)?, None))
                        }
                    })?;
                    anyhow::Ok((server.name, item, loaded))
                })
                .await;
            drop(loading);

            cx.update(|cx| {
                this.update(cx, |this, cx| {
                    match loaded {
                        Ok((source, item, (items, page))) => {
                            this.source = source.into();
                            if this.item.as_ref() != Some(&item) {
                                this.item = Some(item.clone());
                                cx.set_global(SelectedCatalog(Some(item)));
                            }
                            if let Some(page) = &page {
                                this.release_tracks.insert(
                                    TOP_SONGS.to_string(),
                                    Arc::new(page.top_songs.clone()),
                                );
                            }
                            this.page = page.map(Arc::new);
                            this.listing = Listing::Ready(Arc::new(items));
                            this.match_library(cx);
                        }
                        Err(e) => {
                            warn!("could not load the catalog page: {e:#}");
                            this.listing = Listing::Failed;
                        }
                    }
                    cx.notify();
                })
            })
            .ok();
        }));
    }

    fn load_search(&mut self, cx: &mut Context<Self>) {
        self.listing = Listing::Loading;
        self.found = Arc::default();
        self.match_task = None;
        if cx.global::<ActiveView>().0 != self.view {
            self.results = SearchPage::default();
            self.build_release_rows(SEARCH_SONGS.to_string(), Vec::new(), cx);
        }
        cx.notify();

        let query = self.query.clone();
        if query.is_empty() {
            self.load_task = None;
            return;
        }
        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();
        let source = self.search_source(&db);
        let loading = PageLoad::start(self.view);

        self.load_task = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
            let local = {
                let (db, query, source) = (db.clone(), query.clone(), source.clone());
                bg.spawn(async move { search_page(&db, &query, &[], &source) })
                    .await
            };
            if db.apple_tag().is_none() {
                this.update(cx, |this, cx| {
                    this.listing = Listing::Ready(Arc::default());
                    this.show_search(local, cx);
                })
                .ok();
                return;
            }
            if !local.0.is_empty() || !local.1.is_empty() {
                this.update(cx, |this, cx| this.show_search(local, cx)).ok();
            }

            bg.timer(SEARCH_DELAY).await;
            let (loaded, shown) = bg
                .spawn(async move {
                    let loaded = catalog::source(&db).and_then(|server| {
                        let server = server.context("the source was removed")?;
                        let items =
                            catalog::request(&db, &server, |catalog| catalog.search(&query))?;
                        Ok((server.name, items))
                    });
                    let items = loaded.as_ref().map_or(&[][..], |(_, items)| items);
                    let shown = search_page(&db, &query, items, &source);
                    (loaded, shown)
                })
                .await;
            drop(loading);

            this.update(cx, |this, cx| {
                match loaded {
                    Ok((source, items)) => {
                        this.source = source.into();
                        this.found = Arc::new(items);
                        this.listing = Listing::Ready(this.found.clone());
                    }
                    Err(e) => {
                        warn!("could not search apple music: {e:#}");
                        this.listing = Listing::Failed;
                    }
                }
                this.show_search(shown, cx);
            })
            .ok();
        }));
    }

    fn origin(&self, db: &Database) -> Origin {
        Origin::remote(db.source_tag(&self.search_source(db), ServerKind::Apple))
    }

    fn search_source(&self, db: &Database) -> SharedString {
        db.apple_tag()
            .map_or_else(|| self.source.clone(), |tag| tag.name.into())
    }

    fn show_search(
        &mut self,
        (results, songs): (SearchPage, Vec<Arc<SongEntry>>),
        cx: &mut Context<Self>,
    ) {
        self.results = results;
        self.build_release_rows(SEARCH_SONGS.to_string(), songs, cx);
        self.shown_query = self.query.clone();
        cx.notify();
    }

    fn reveal(&mut self, cx: &mut Context<Self>) {
        if !cx.global::<Search>().reveal {
            return;
        }
        cx.update_global::<Search, _>(|search, _| search.reveal = false);
        if let Some(window) = cx.active_window().or_else(|| cx.windows().first().copied()) {
            cx.defer(move |cx| {
                window
                    .update(cx, |_, window, cx| open_search(window, cx))
                    .ok();
            });
        }
    }

    fn match_search(&mut self, cx: &mut Context<Self>) {
        if self.query.is_empty() || matches!(self.listing, Listing::Loading) {
            return;
        }
        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();
        let query = self.query.clone();
        let found = self.found.clone();
        let source = self.search_source(&db);

        self.match_task = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
            let shown = bg
                .spawn(async move { search_page(&db, &query, &found, &source) })
                .await;

            this.update(cx, |this, cx| this.show_search(shown, cx)).ok();
        }));
    }

    fn match_library(&mut self, cx: &mut Context<Self>) {
        if self.view == AppView::CatalogSearch {
            self.match_search(cx);
            return;
        }
        let songs = match (&self.listing, self.view) {
            (Listing::Ready(items), AppView::CatalogAlbum | AppView::CatalogPlaylist) => {
                Some(items.clone())
            }
            _ => None,
        };
        let discography = match (&self.listing, self.view) {
            (Listing::Ready(items), AppView::CatalogArtist) => Some(items.clone()),
            _ => None,
        };
        let releases: Vec<(String, Arc<Vec<Item>>)> = self
            .release_tracks
            .iter()
            .map(|(id, items)| (id.clone(), items.clone()))
            .collect();
        if songs.is_none() && discography.is_none() && releases.is_empty() {
            return;
        }
        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();
        let source = self.source.clone();

        self.match_task = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
            let (songs, matches, releases) = bg
                .spawn(async move {
                    let songs = songs.map(|items| song_rows(&db, &items, &source));
                    let matches = discography.map(|items| catalog_item_badges(&db, &items));
                    let releases: Vec<_> = releases
                        .into_iter()
                        .map(|(id, items)| (id, song_rows(&db, &items, &source)))
                        .collect();
                    (songs, matches, releases)
                })
                .await;

            cx.update(|cx| {
                this.update(cx, |this, cx| {
                    if let Some(songs) = songs {
                        let changed = { !same_song_rows(&this.songs_cache.borrow(), &songs) };
                        if changed {
                            *this.songs_cache.borrow_mut() = songs;
                            this.table
                                .update(cx, |_, cx| cx.emit(SongTableEvent::NewRows));
                        }
                    }
                    if let Some(matches) = matches {
                        this.release_badges = matches;
                    }
                    for (id, rows) in releases {
                        this.build_release_rows(id, rows, cx);
                    }
                    cx.notify();
                })
            })
            .ok();
        }));
    }

    fn toggle_release(&mut self, album_id: String, cx: &mut Context<Self>) {
        cx.notify();
        if self.expanded.remove(&album_id) {
            return;
        }
        self.expanded.insert(album_id.clone());
        if self.release_tracks.contains_key(&album_id) {
            return;
        }

        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();
        let id = album_id.clone();
        let loading = PageLoad::start(self.view);
        let task = cx.spawn(async move |this, cx: &mut AsyncApp| {
            let request_id = id.clone();
            let loaded = bg
                .spawn(async move {
                    let Some(server) = catalog::source(&db)? else {
                        anyhow::bail!("the source was removed");
                    };
                    catalog::request(&db, &server, |catalog| {
                        catalog.tracks(ItemKind::Album, &request_id)
                    })
                })
                .await;
            drop(loading);

            cx.update(|cx| {
                this.update(cx, |this, cx| {
                    match loaded {
                        Ok(items) => {
                            this.release_tracks.insert(id, Arc::new(items));
                            this.match_library(cx);
                        }
                        Err(e) => {
                            warn!("could not load the album: {e:#}");
                            this.expanded.remove(&id);
                        }
                    }
                    cx.notify();
                })
            })
            .ok();
        });
        self.track_tasks.insert(album_id, task);
    }

    fn build_release_rows(
        &mut self,
        album_id: String,
        rows: Vec<Arc<SongEntry>>,
        cx: &mut Context<Self>,
    ) {
        if self
            .release_entries
            .get(&album_id)
            .is_some_and(|known| same_song_rows(known, &rows))
        {
            return;
        }
        let show_cover = album_id == SEARCH_SONGS || album_id == TOP_SONGS;
        let items = track_items(cx, rows.clone(), show_cover);
        self.release_entries.insert(album_id.clone(), rows);
        self.release_rows.insert(album_id, items);
    }

    fn status(&self, text: &'static str, variables: &Variables) -> AnyElement {
        flex_row()
            .id("catalog-status")
            .w_full()
            .p(px(variables.padding_24))
            .text_color(variables.text_secondary)
            .child(text)
            .into_any_element()
    }

    fn render_search(&self, variables: &Variables, columns: usize) -> AnyElement {
        if self.query.is_empty() {
            return self.status("Type to search", variables);
        }
        let cards = |kind: ItemKind, id: &str, limit: usize| {
            let owned = self
                .results
                .owned
                .iter()
                .filter(|tile| tile.kind() == kind)
                .map(|tile| {
                    let card = owned_card(tile, self.context_menu.clone());
                    (tile.badges.clone(), card)
                });
            let remote = of_kind(&self.results.remote, kind)
                .into_iter()
                .enumerate()
                .map(|(position, item)| {
                    let card = catalog_menu_tile(
                        format!("{id}-{position}"),
                        &item,
                        self.context_menu.clone(),
                    );
                    (self.results.remote_badges.clone(), card)
                });
            lifted(owned.chain(remote).take(limit).collect())
        };
        let (artist_badge, artists) = cards(ItemKind::Artist, "search-artist", columns);
        let (album_badge, albums) = cards(ItemKind::Album, "search-album", columns * 2);
        let (playlist_badge, playlists) = cards(ItemKind::Playlist, "search-playlist", columns);
        let songs = self
            .release_rows
            .get(SEARCH_SONGS)
            .filter(|rows| !rows.is_empty());
        let empty =
            artists.is_empty() && albums.is_empty() && playlists.is_empty() && songs.is_none();
        let note = match &self.listing {
            Listing::Failed => Some("Could not search Apple Music"),
            _ if empty && self.shown_query == self.query => Some("No Results Found"),
            _ => None,
        };

        div()
            .id("catalog-search-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .page()
            .child(
                flex_col()
                    .w_full()
                    .p(px(variables.padding_24))
                    .gap(px(variables.padding_24))
                    .when_some(songs, |this, rows| {
                        this.child(section("Songs", song_list(Some(rows)), variables))
                    })
                    .when(!albums.is_empty(), |this| {
                        this.child(section_badged(
                            "Albums",
                            album_badge,
                            grid(albums, columns),
                            variables,
                        ))
                    })
                    .when(!artists.is_empty(), |this| {
                        this.child(section_badged(
                            "Artists",
                            artist_badge,
                            grid(artists, columns),
                            variables,
                        ))
                    })
                    .when(!playlists.is_empty(), |this| {
                        this.child(section_badged(
                            "Playlists",
                            playlist_badge,
                            grid(playlists, columns),
                            variables,
                        ))
                    })
                    .when_some(note, |this, note| {
                        this.child(div().text_color(variables.text_secondary).child(note))
                    }),
            )
            .child(self.context_menu.clone())
            .into_any_element()
    }

    fn render_songs(
        &self,
        item: &Item,
        songs: &[Item],
        variables: &Variables,
        cx: &App,
    ) -> AnyElement {
        let is_album = self.view == AppView::CatalogAlbum;

        let duration = songs.iter().map(|s| s.duration_ms / 1000).sum::<u32>() as i32;
        let genres: BTreeSet<&str> = item.genres.iter().map(String::as_str).collect();
        let mut meta = Vec::new();
        if is_album {
            meta.extend(item.year().map(str::to_string));
        } else if !item.artist.is_empty() {
            meta.push(item.artist.clone());
        }
        if matches!(self.listing, Listing::Ready(_)) {
            meta.push(counted(songs.len(), "song"));
            meta.push(total_duration_string(duration));
        }
        if !genres.is_empty() {
            meta.push(genres.into_iter().collect::<Vec<_>>().join(", "));
        }

        let songs_for_play = self.songs_cache.clone();
        let songs_for_shuffle = self.songs_cache.clone();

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
                    .child(item.title.clone()),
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
                            .child(meta.join(" \u{00B7} ")),
                    )
                    .children(source_suffix(
                        "catalog-source",
                        &self.origin(cx.global::<Database>()),
                        variables,
                    )),
            )
            .child(
                flex_row()
                    .gap(px(variables.padding_8))
                    .pt(px(variables.padding_8))
                    .child(
                        Button::new("catalog-play-button")
                            .icon(icons::PLAY)
                            .items_center()
                            .gap(px(variables.padding_8))
                            .bg_color(variables.accent)
                            .color(variables.background)
                            .hover_color(variables.background)
                            .hover(|s| s.bg(variables.accent_hover))
                            .on_click(move |_event, _window, cx| {
                                let ids = library_ids(&songs_for_play.borrow());
                                if ids.is_empty() {
                                    report_unavailable();
                                } else {
                                    play_song_ids_now(ids, cx);
                                }
                            }),
                    )
                    .child(
                        Button::new("catalog-shuffle-button")
                            .icon(icons::SHUFFLE)
                            .items_center()
                            .gap(px(variables.padding_8))
                            .on_click(move |_event, _window, cx| {
                                let ids = library_ids(&songs_for_shuffle.borrow());
                                if ids.is_empty() {
                                    report_unavailable();
                                } else {
                                    play_song_ids_shuffled(ids, cx);
                                }
                            }),
                    ),
            );

        let sidebar = flex_col()
            .w(px(COVER_SIZE))
            .flex_shrink_0()
            .gap(px(variables.padding_16))
            .child(
                div().size(px(COVER_SIZE)).bg(variables.border).children(
                    item.artwork
                        .as_deref()
                        .and_then(remote_cover_uri)
                        .map(|uri| {
                            img(format!("{uri}?size={}", COVER_SIZE as u32))
                                .size(px(COVER_SIZE))
                                .object_fit(ObjectFit::Cover)
                        }),
                ),
            )
            .when(is_album && !item.artist.is_empty(), |this| {
                this.children(item.credits(songs).into_iter().enumerate().map(
                    |(position, artist)| {
                        let name = artist.title.clone();
                        flex_row()
                            .id(("catalog-album-artist", position))
                            .gap(px(variables.padding_8))
                            .items_center()
                            .cursor_pointer()
                            .hover(|s| s.text_color(variables.text_hover).underline())
                            .on_click(move |_event, window, cx| {
                                open_artist_named(&name, window, cx)
                            })
                            .child(cover(
                                36.0,
                                artist.artwork.as_deref().and_then(remote_cover_uri),
                                true,
                                variables,
                                None::<fn(&mut Window, &mut App)>,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .line_height(px(18.0))
                                    .child(artist.title),
                            )
                    },
                ))
            });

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
    }

    fn render_artist(
        &self,
        item: &Item,
        variables: &Variables,
        columns: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let albums = match &self.listing {
            Listing::Ready(albums) => Some(albums.clone()),
            _ => None,
        };
        let stats = albums
            .as_ref()
            .map(|albums| counted(albums.len(), "album"))
            .unwrap_or_default();

        let releases = match albums {
            None if matches!(self.listing, Listing::Failed) => {
                self.status("Could not load this page", variables)
            }
            None => div().into_any_element(),
            Some(albums) => {
                let rows: Vec<_> = albums
                    .iter()
                    .enumerate()
                    .map(|(position, album)| {
                        let badges = self.release_badges.get(position);
                        self.release(album, badges, variables, cx)
                    })
                    .collect();
                let page = self.page.clone().unwrap_or_default();
                flex_col()
                    .w_full()
                    .p(px(variables.padding_24))
                    .pt(px(0.0))
                    .gap(px(variables.padding_24))
                    .when(!page.top_songs.is_empty(), |this| {
                        this.child(section(
                            "Top Songs",
                            song_list(self.release_rows.get(TOP_SONGS)),
                            variables,
                        ))
                    })
                    .child(section(
                        "Discography",
                        flex_col()
                            .w_full()
                            .gap(px(variables.padding_16))
                            .children(rows),
                        variables,
                    ))
                    .when(!page.appears_on.is_empty(), |this| {
                        this.child(badged_grid(
                            "Appears On",
                            "catalog-appears",
                            &page.appears_on,
                            columns,
                            2,
                            &self.context_menu,
                            variables,
                            cx,
                        ))
                    })
                    .when(!page.similar.is_empty(), |this| {
                        this.child(badged_grid(
                            "Similar Artists",
                            "catalog-similar",
                            &page.similar,
                            columns,
                            1,
                            &self.context_menu,
                            variables,
                            cx,
                        ))
                    })
                    .into_any_element()
            }
        };

        div()
            .id("catalog-artist-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .page()
            .child(
                flex_col()
                    .w_full()
                    .child(hero(
                        item.title.clone(),
                        item.artwork
                            .as_deref()
                            .and_then(remote_cover_uri)
                            .or_else(|| {
                                self.page
                                    .as_ref()
                                    .and_then(|page| page.artwork.as_deref())
                                    .and_then(remote_cover_uri)
                            }),
                        stats,
                        &self.origin(cx.global::<Database>()),
                        div(),
                        variables,
                    ))
                    .child(releases),
            )
            .child(self.context_menu.clone())
            .into_any_element()
    }

    fn release(
        &self,
        album: &Item,
        badges: Option<&Vec<SourceBadge>>,
        variables: &Variables,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let expanded = self.expanded.contains(&album.id);
        let tracks = match self.release_rows.get(&album.id) {
            _ if !expanded => Vec::new(),
            Some(rows) => rows
                .iter()
                .cloned()
                .map(IntoElement::into_any_element)
                .collect(),
            None => Vec::new(),
        };
        let subtitle: Vec<String> = [
            album.year().map(str::to_string),
            album
                .track_count
                .map(|count| counted(count as usize, "song")),
        ]
        .into_iter()
        .flatten()
        .collect();

        let toggle_id = album.id.clone();
        let play_item = album.clone();
        let open_item = album.clone();
        let menu_item = album.clone();
        let menu = self.context_menu.clone();

        let db = cx.global::<Database>();
        let badges = with_apple_badge(
            db,
            with_song_badges(
                db,
                badges.map_or(&[][..], Vec::as_slice),
                self.release_entries.get(&album.id),
            ),
        );
        release_row(
            format!("catalog-album-{}", album.id),
            album.artwork.as_deref().and_then(remote_cover_uri),
            album.title.clone(),
            subtitle.join(" \u{00B7} "),
            badges,
            expanded,
            variables,
            cx.listener(move |this, _event, _window, cx| {
                this.toggle_release(toggle_id.clone(), cx);
            }),
            move |_window, cx| play_catalog_item(play_item.clone(), cx),
            move |event, _window, cx| {
                let items = catalog_context_menu_items(menu_item.clone(), cx);
                menu.update(cx, |menu, cx| menu.show(event.position, items, cx));
            },
            Some(move |window: &mut Window, cx: &mut App| {
                open_catalog(open_item.clone(), window, cx);
            }),
            tracks,
        )
        .into_any_element()
    }
}

impl Render for CatalogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let variables = *cx.global::<Variables>();
        let columns = grid_columns(window, cx);

        let body = match (&self.item, &self.listing) {
            _ if self.view == AppView::CatalogSearch => self.render_search(&variables, columns),
            (Some(item), _) if self.view == AppView::CatalogArtist => {
                self.render_artist(item, &variables, columns, cx)
            }
            (Some(item), Listing::Ready(songs)) => self.render_songs(item, songs, &variables, cx),
            (Some(item), Listing::Loading) => self.render_songs(item, &[], &variables, cx),
            (_, Listing::Failed) => self.status("Could not load this page", &variables),
            _ => div().into_any_element(),
        };

        flex_col().size_full().child(body)
    }
}
