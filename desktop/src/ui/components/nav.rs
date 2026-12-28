use gpui::{prelude::FluentBuilder, *};
use std::ops::Range;

use crate::{
    data::{
        catalog::{self, Item},
        db::Database,
        models::{Cuid, ItemKind},
    },
    ui::{
        app::MainWindow,
        views::{
            AppView, SelectedAlbum, SelectedArtist, SelectedCatalog, SelectedPlaylist,
            SelectedSource,
        },
    },
};

fn navigate(view: AppView, window: &mut Window, cx: &mut App) {
    if let Some(Some(root)) = window.root::<MainWindow>() {
        root.update(cx, |main, cx| main.set_current_view(view, window, cx));
    }
}

pub fn open_album(id: Cuid, window: &mut Window, cx: &mut App) {
    cx.set_global(SelectedAlbum(Some(id)));
    navigate(AppView::Album, window, cx);
}

pub fn open_artist(id: Cuid, window: &mut Window, cx: &mut App) {
    cx.set_global(SelectedArtist(Some(id)));
    navigate(AppView::Artist, window, cx);
}

#[derive(Clone)]
pub enum SongAlbum {
    Library(Cuid),
    Catalog(Box<Item>),
}

impl SongAlbum {
    pub fn of(db: &Database, song_id: &Cuid, album_id: Option<&Cuid>) -> Option<Self> {
        match album_id {
            Some(id) => Some(Self::Library(id.clone())),
            None => db
                .held_item(song_id)?
                .album_page()
                .map(|album| Self::Catalog(Box::new(album))),
        }
    }

    pub fn open(self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Library(id) => open_album(id, window, cx),
            Self::Catalog(album) => open_catalog(*album, window, cx),
        }
    }
}

fn owned(item: &Item, cx: &App) -> Option<Cuid> {
    if !matches!(item.kind, ItemKind::Album | ItemKind::Artist) {
        return None;
    }
    let db = cx.global::<Database>();
    catalog::library_matches(db, std::slice::from_ref(item))
        .ok()
        .and_then(|matches| matches.into_iter().next().flatten())
}

pub fn open_playlist(id: Cuid, window: &mut Window, cx: &mut App) {
    cx.update_global::<SelectedPlaylist, _>(|selected, _| {
        selected.id = Some(id);
        selected.focus_title = false;
    });
    navigate(AppView::Playlist, window, cx);
}

pub fn open_search(window: &mut Window, cx: &mut App) {
    navigate(AppView::CatalogSearch, window, cx);
}

pub fn open_catalog(item: Item, window: &mut Window, cx: &mut App) {
    match (owned(&item, cx), item.kind) {
        (Some(id), ItemKind::Album) => return open_album(id, window, cx),
        (Some(id), ItemKind::Artist) => return open_artist(id, window, cx),
        _ => {}
    }
    let view = match item.kind {
        ItemKind::Album => AppView::CatalogAlbum,
        ItemKind::Artist => AppView::CatalogArtist,
        ItemKind::Playlist => AppView::CatalogPlaylist,
        ItemKind::Song => return,
    };
    cx.set_global(SelectedCatalog(Some(item)));
    navigate(view, window, cx);
}

pub fn open_missing_songs(source: String, window: &mut Window, cx: &mut App) {
    cx.set_global(SelectedSource(Some(source)));
    navigate(AppView::MissingSongs, window, cx);
}

pub fn open_artist_named(name: &str, window: &mut Window, cx: &mut App) {
    let artist = cx
        .global::<Database>()
        .get_artist_by_name(name)
        .ok()
        .flatten();
    if let Some(artist) = artist {
        open_artist(artist.id, window, cx);
        return;
    }
    if cx.global::<Database>().apple_tag().is_some() {
        open_catalog(Item::artist_named(name), window, cx);
    }
}

#[derive(IntoElement)]
pub struct ArtistLine {
    id: SharedString,
    text: SharedString,
    ranges: Vec<Range<usize>>,
}

impl ArtistLine {
    pub fn new(
        id: impl Into<SharedString>,
        text: impl Into<SharedString>,
        ranges: Vec<Range<usize>>,
    ) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            ranges,
        }
    }
}

impl RenderOnce for ArtistLine {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ArtistLine { id, text, ranges } = self;

        let hovered =
            window.use_keyed_state(ElementId::Name(format!("{id}-state").into()), cx, |_, _| {
                None::<usize>
            });
        let current = *hovered.read(cx);

        let mut styled = StyledText::new(text.clone());
        if let Some(range) = current.and_then(|ix| ranges.get(ix)) {
            styled = styled.with_highlights([(
                range.clone(),
                HighlightStyle {
                    underline: Some(UnderlineStyle {
                        thickness: px(1.0),
                        color: None,
                        wavy: false,
                    }),
                    ..Default::default()
                },
            )]);
        }

        let names: Vec<String> = ranges.iter().map(|r| text[r.clone()].to_string()).collect();
        let hovered_for_text = hovered.clone();
        let hovered_for_leave = hovered.clone();
        let hovered_for_down = hovered.clone();
        let hovered_for_click = hovered;

        div()
            .id(ElementId::Name(id.clone()))
            .min_w_0()
            .when_some(current, |this, _| this.cursor_pointer())
            .on_hover(move |is_hovered, _window, cx| {
                if !is_hovered {
                    hovered_for_leave.update(cx, |state, cx| {
                        if state.take().is_some() {
                            cx.notify();
                        }
                    });
                }
            })
            .on_mouse_down(MouseButton::Left, move |_event, _window, cx| {
                if hovered_for_down.read(cx).is_some() {
                    cx.stop_propagation();
                }
            })
            .on_click(move |_event, window, cx| {
                let current = *hovered_for_click.read(cx);
                if let Some(name) = current.and_then(|ix| names.get(ix)) {
                    open_artist_named(name, window, cx);
                }
            })
            .child(
                InteractiveText::new(ElementId::Name(format!("{id}-text").into()), styled)
                    .on_hover(move |ix, _event, _window, cx| {
                        let next = ix.and_then(|ix| ranges.iter().position(|r| r.contains(&ix)));
                        hovered_for_text.update(cx, |state, cx| {
                            if *state != next {
                                *state = next;
                                cx.notify();
                            }
                        });
                    }),
            )
    }
}
