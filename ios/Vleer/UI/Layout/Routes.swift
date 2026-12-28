import SwiftUI
import VleerKit

extension View {
    func routes() -> some View {
        self
            .navigationDestination(for: AlbumInfo.self) { AlbumDetailView(album: $0) }
            .navigationDestination(for: ArtistInfo.self) { ArtistDetailView(artist: $0) }
            .navigationDestination(for: PlaylistInfo.self) { PlaylistDetailView(playlist: $0) }
            .navigationDestination(for: GenreInfo.self) { GenreDetailView(genre: $0) }
            .navigationDestination(for: CatalogItem.self) { CatalogPageView(item: $0) }
            .navigationDestination(for: LibrarySection.self) { $0.destination }
            .navigationDestination(for: ServerInfo.self) { ServerDetailView(server: $0) }
            .navigationDestination(for: SettingsRoute.self) { route in
                switch route {
                case .root: SettingsView()
                case .general: GeneralView()
                case .appearance: AppearanceView()
                case .playback: PlaybackView()
                case .equalizer: EqualizerView()
                case .servers: ServersView()
                case .privacy: PrivacyView()
                case .integrations: IntegrationsView()
                case .about: AboutView()
                case .missing(let folder): MissingSongsView(folder: folder)
                }
            }
    }
}
