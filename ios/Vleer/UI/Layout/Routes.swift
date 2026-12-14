import SwiftUI
import VleerKit

extension View {
    func routes() -> some View {
        self
            .navigationDestination(for: AlbumInfo.self) { AlbumDetailView(album: $0) }
            .navigationDestination(for: ArtistInfo.self) { ArtistDetailView(artist: $0) }
            .navigationDestination(for: PlaylistInfo.self) { PlaylistDetailView(playlist: $0) }
            .navigationDestination(for: GenreInfo.self) { GenreDetailView(genre: $0) }
            .navigationDestination(for: LibrarySection.self) { $0.destination }
    }
}
