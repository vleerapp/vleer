mod album;
mod albums;
mod artist;
mod artists;
pub(super) mod catalog;
mod genres;
mod home;
mod missing;
mod playlist;
mod playlists;
mod settings;
mod songs;

pub use settings::SettingsView;

use gpui::*;
use std::collections::HashMap;

use crate::data::catalog::Item;
use crate::data::models::Cuid;
use crate::ui::views::{
    album::AlbumView, albums::AlbumsView, artist::ArtistView, artists::ArtistsView,
    catalog::CatalogView, genres::GenresView, home::HomeView, missing::MissingSongsView,
    playlist::PlaylistView, playlists::PlaylistsView, songs::SongsView,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AppView {
    #[default]
    Home,
    Songs,
    Settings,
    MissingSongs,
    Albums,
    Album,
    Artist,
    Artists,
    Genres,
    Playlists,
    Playlist,
    CatalogAlbum,
    CatalogArtist,
    CatalogPlaylist,
    CatalogSearch,
}

impl AppView {
    pub fn title(&self) -> &'static str {
        match self {
            AppView::Home => "Home",
            AppView::Songs => "Songs",
            AppView::Settings => "Settings",
            AppView::MissingSongs => "Missing songs",
            AppView::Albums => "Albums",
            AppView::Album => "Album",
            AppView::Artist => "Artist",
            AppView::Artists => "Artists",
            AppView::Genres => "Genres",
            AppView::Playlists => "Playlists",
            AppView::Playlist => "Playlist",
            AppView::CatalogAlbum => "Album",
            AppView::CatalogArtist => "Artist",
            AppView::CatalogPlaylist => "Playlist",
            AppView::CatalogSearch => "Search",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActiveView(pub AppView);

impl Default for ActiveView {
    fn default() -> Self {
        Self(AppView::Home)
    }
}

impl Global for ActiveView {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectedAlbum(pub Option<Cuid>);

impl Global for SelectedAlbum {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavState {
    pub back: bool,
    pub forward: bool,
}

impl Global for NavState {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectedSource(pub Option<String>);

impl Global for SelectedSource {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectedArtist(pub Option<Cuid>);

impl Global for SelectedArtist {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectedPlaylist {
    pub id: Option<Cuid>,
    pub focus_title: bool,
}

impl Global for SelectedPlaylist {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectedCatalog(pub Option<Item>);

impl Global for SelectedCatalog {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavEntry {
    pub view: AppView,
    pub album: Option<Cuid>,
    pub artist: Option<Cuid>,
    pub playlist: Option<Cuid>,
    pub source: Option<String>,
    pub catalog: Option<Item>,
}

impl NavEntry {
    pub fn capture(view: AppView, cx: &App) -> Self {
        Self {
            view,
            album: (view == AppView::Album)
                .then(|| cx.global::<SelectedAlbum>().0.clone())
                .flatten(),
            artist: (view == AppView::Artist)
                .then(|| cx.global::<SelectedArtist>().0.clone())
                .flatten(),
            playlist: (view == AppView::Playlist)
                .then(|| cx.global::<SelectedPlaylist>().id.clone())
                .flatten(),
            source: (view == AppView::MissingSongs)
                .then(|| cx.global::<SelectedSource>().0.clone())
                .flatten(),
            catalog: matches!(
                view,
                AppView::CatalogAlbum | AppView::CatalogArtist | AppView::CatalogPlaylist
            )
            .then(|| cx.global::<SelectedCatalog>().0.clone())
            .flatten(),
        }
    }

    pub fn starts_at_top(&self) -> bool {
        matches!(
            self.view,
            AppView::Album
                | AppView::Artist
                | AppView::Playlist
                | AppView::MissingSongs
                | AppView::CatalogAlbum
                | AppView::CatalogArtist
                | AppView::CatalogPlaylist
                | AppView::CatalogSearch
        )
    }

    pub fn restore(&self, cx: &mut App) {
        if let Some(album) = self.album.clone() {
            cx.set_global(SelectedAlbum(Some(album)));
        }
        if let Some(artist) = self.artist.clone() {
            cx.set_global(SelectedArtist(Some(artist)));
        }
        if let Some(source) = self.source.clone() {
            cx.set_global(SelectedSource(Some(source)));
        }
        if let Some(item) = self.catalog.clone() {
            cx.set_global(SelectedCatalog(Some(item)));
        }
        if let Some(playlist) = self.playlist.clone() {
            cx.update_global::<SelectedPlaylist, _>(|sel, _| {
                sel.id = Some(playlist);
                sel.focus_title = false;
            });
        }
    }
}

#[derive(Debug)]
pub struct NavHistory {
    current: NavEntry,
    back: Vec<(NavEntry, Pixels)>,
    forward: Vec<(NavEntry, Pixels)>,
}

impl NavHistory {
    pub fn new(view: AppView) -> Self {
        Self {
            current: NavEntry {
                view,
                album: None,
                artist: None,
                playlist: None,
                source: None,
                catalog: None,
            },
            back: Vec::new(),
            forward: Vec::new(),
        }
    }

    pub fn state(&self) -> NavState {
        NavState {
            back: !self.back.is_empty(),
            forward: !self.forward.is_empty(),
        }
    }

    pub fn push(&mut self, entry: NavEntry, leaving: Pixels) -> bool {
        if self.current == entry {
            return false;
        }
        self.back
            .push((std::mem::replace(&mut self.current, entry), leaving));
        self.forward.clear();
        true
    }

    pub fn go_back(&mut self, leaving: Pixels) -> Option<(NavEntry, Pixels)> {
        let (entry, scroll) = self.back.pop()?;
        self.forward
            .push((std::mem::replace(&mut self.current, entry.clone()), leaving));
        Some((entry, scroll))
    }

    pub fn go_forward(&mut self, leaving: Pixels) -> Option<(NavEntry, Pixels)> {
        let (entry, scroll) = self.forward.pop()?;
        self.back
            .push((std::mem::replace(&mut self.current, entry.clone()), leaving));
        Some((entry, scroll))
    }
}

pub struct ViewRegistry;

impl ViewRegistry {
    pub fn register_all(window: &mut Window, cx: &mut App) -> HashMap<AppView, AnyView> {
        let mut views = HashMap::new();

        views.insert(AppView::Home, cx.new(|cx| HomeView::new(window, cx)).into());

        views.insert(
            AppView::Songs,
            cx.new(|cx| SongsView::new(window, cx)).into(),
        );

        views.insert(
            AppView::Settings,
            cx.new(|cx| SettingsView::new(window, cx)).into(),
        );

        views.insert(
            AppView::MissingSongs,
            cx.new(|cx| MissingSongsView::new(window, cx)).into(),
        );

        views.insert(
            AppView::Albums,
            cx.new(|cx| AlbumsView::new(window, cx)).into(),
        );

        views.insert(
            AppView::Album,
            cx.new(|cx| AlbumView::new(window, cx)).into(),
        );

        views.insert(
            AppView::Artists,
            cx.new(|cx| ArtistsView::new(window, cx)).into(),
        );

        views.insert(
            AppView::Artist,
            cx.new(|cx| ArtistView::new(window, cx)).into(),
        );

        views.insert(
            AppView::Genres,
            cx.new(|cx| GenresView::new(window, cx)).into(),
        );

        views.insert(
            AppView::Playlists,
            cx.new(|cx| PlaylistsView::new(window, cx)).into(),
        );

        views.insert(
            AppView::Playlist,
            cx.new(|cx| PlaylistView::new(window, cx)).into(),
        );

        for view in [
            AppView::CatalogAlbum,
            AppView::CatalogArtist,
            AppView::CatalogPlaylist,
            AppView::CatalogSearch,
        ] {
            views.insert(view, cx.new(|cx| CatalogView::new(view, cx)).into());
        }

        views
    }
}
