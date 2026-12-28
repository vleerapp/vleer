mod catalog;
mod core;
mod downloads;
mod error;
mod library;
mod lyrics;
mod playback;
mod playlists;
mod servers;
mod settings;
mod stream;
mod types;

pub use catalog::{
    AlbumTrack, ArtistRelease, ArtistReleases, CatalogAlbumPage, CatalogArtistPage, CatalogCredit,
    CatalogItem, CatalogRow, CatalogShelf, CatalogSource, LibraryPage, SearchEntry, SearchPage,
    catalog_credits,
};
pub use core::{CoreEvent, CoreListener, VleerCore};
pub use downloads::*;
pub use error::VleerError;
pub use library::*;
pub use lyrics::*;
pub use playlists::*;
pub use servers::*;
pub use settings::*;
pub use stream::AudioStream;
pub use types::*;

uniffi::setup_scaffolding!();
