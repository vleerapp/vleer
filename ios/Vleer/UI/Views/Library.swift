import SwiftUI
import VleerKit

enum LibrarySection: String, CaseIterable, Identifiable, Hashable {
    case songs = "Songs"
    case albums = "Albums"
    case artists = "Artists"
    case playlists = "Playlists"
    case genres = "Genres"

    var id: String { rawValue }

    var icon: String {
        switch self {
        case .songs: "songs"
        case .albums: "album"
        case .artists: "artist"
        case .playlists: "playlist"
        case .genres: "genres"
        }
    }

    @ViewBuilder
    var destination: some View {
        switch self {
        case .songs: SongsView()
        case .albums: AlbumsView()
        case .artists: ArtistsView()
        case .playlists: PlaylistsView()
        case .genres: GenresView()
        }
    }
}

struct LibraryView: View {
    @Environment(Engine.self) private var engine
    @State private var recent: [LibraryEntryInfo] = []

    var body: some View {
        NavigationStack(path: engine.pathBinding(.library)) {
            ScrollView {
                VStack(alignment: .leading, spacing: Theme.gap) {
                    VStack(spacing: 0) {
                        RootTitle(title: "Library")
                            .padding(.bottom, Theme.gapSmall)
                        ForEach(LibrarySection.allCases) { section in
                            NavigationLink(value: section) {
                                NavigationRow(icon: section.icon, title: section.rawValue)
                            }
                            .buttonStyle(.plain)
                            Rectangle()
                                .fill(Theme.elementHover)
                                .frame(height: 1)
                                .padding(.leading, Theme.icon + Theme.gap)
                        }
                    }

                    if !recent.isEmpty {
                        VStack(alignment: .leading, spacing: Theme.gap) {
                            SectionTitle(title: "Recently Added")
                            LazyVGrid(columns: Theme.gridColumns, spacing: Theme.gap) {
                                ForEach(recent, id: \.id) { entry in
                                    entryCard(entry)
                                }
                            }
                        }
                    }
                }
                .padding(.horizontal, Theme.margin)
                .padding(.top, Theme.margin)
            }
            .screenBackground()
            .rootTitle("Library")
            .routes()
        }
        .task(id: engine.libraryVersion + engine.coversVersion) {
            let core = engine.core
            let entries = (try? await Task.detached { try core.libraryRecent(limit: 200) }.value) ?? []
            let shown: Set<String> = ["Album", "Artist", "Playlist"]
            recent = entries.filter { shown.contains($0.kind) }.prefix(60).map { $0 }
        }
    }

    @ViewBuilder
    private func entryCard(_ entry: LibraryEntryInfo) -> some View {
        switch entry.kind {
        case "Album":
            NavigationLink(value: AlbumInfo(id: entry.id, title: entry.title, artist: entry.subtitle, imageId: entry.imageId, year: nil)) {
                MediaCard(imageId: entry.imageId, title: entry.title, subtitle: entry.subtitle)
            }
            .buttonStyle(.plain)
            .menu(.album(AlbumInfo(id: entry.id, title: entry.title, artist: entry.subtitle, imageId: entry.imageId, year: nil)))
        case "Artist":
            NavigationLink(value: ArtistInfo(id: entry.id, name: entry.title, imageId: entry.imageId)) {
                MediaCard(imageId: entry.imageId, title: entry.title, subtitle: "Artist", circular: true)
            }
            .buttonStyle(.plain)
            .menu(.artist(ArtistInfo(id: entry.id, name: entry.title, imageId: entry.imageId)))
        case "Playlist":
            NavigationLink(value: PlaylistInfo(id: entry.id, name: entry.title, imageId: entry.imageId, songCount: 0)) {
                MediaCard(imageId: entry.imageId, title: entry.title, subtitle: "Playlist")
            }
            .buttonStyle(.plain)
            .menu(.playlist(PlaylistInfo(id: entry.id, name: entry.title, imageId: entry.imageId, songCount: 0)))
        default:
            EmptyView()
        }
    }
}
