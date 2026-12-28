import SwiftUI
import VleerKit

enum LibrarySection: String, CaseIterable, Identifiable, Hashable {
    case songs = "Songs"
    case albums = "Albums"
    case artists = "Artists"
    case genres = "Genres"

    var id: String { rawValue }

    var icon: String {
        switch self {
        case .songs: "songs"
        case .albums: "album"
        case .artists: "artist"
        case .genres: "genres"
        }
    }

    @ViewBuilder
    var destination: some View {
        switch self {
        case .songs: SongsView()
        case .albums: AlbumsView()
        case .artists: ArtistsView()
        case .genres: GenresView()
        }
    }
}

struct LibraryView: View {
    @Environment(Engine.self) private var engine
    @State private var recent: [LibraryEntryInfo] = []
    @State private var empty = false

    var body: some View {
        NavigationStack(path: engine.pathBinding(.library)) {
            ScrollView {
                VStack(alignment: .leading, spacing: Theme.gap) {
                    VStack(spacing: 0) {
                        RootTitle(title: "Library") {
                            RootBar(tab: .library) { AccountButton() }
                        }
                        .barRow
                            .padding(.bottom, Theme.gapSmall)
                        StatusList()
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

                    if empty {
                        EmptyState(
                            icon: "library",
                            title: "Nothing here yet",
                            message: "Add a music folder or a server in Settings."
                        )
                    }

                    if !recent.isEmpty {
                        VStack(alignment: .leading, spacing: Theme.gap) {
                            let shared = engine.sharedApple(recent.map { entryBadges($0) })
                            SectionTitle(title: "Recently Added", badges: shared)
                            LazyVGrid(columns: Theme.gridColumns, spacing: Theme.gap) {
                                ForEach(recent, id: \.id) { entry in
                                    entryCard(entry, badged: shared == nil)
                                }
                            }
                        }
                    }
                }
                .padding(.horizontal, Theme.margin)
                .fillsViewport(empty)
            }
            .scrollIndicators(empty ? .hidden : .automatic)
            .screenBackground()
            .tabRoot("Library", tab: .library)
            .appMenu()
            .routes()
        }
        .onAppear {
            guard recent.isEmpty else { return }
            recent = Self.cards((try? engine.core.libraryRecent(limit: 200)) ?? [])
        }
        .task(id: engine.libraryVersion) {
            let core = engine.core
            let entries = (try? await Task.detached { try core.libraryRecent(limit: 200) }.value) ?? []
            recent = Self.cards(entries)
            let added = (try? await Task.detached { try core.recentlyAdded(limit: 1) }.value) ?? []
            empty = recent.isEmpty && added.isEmpty
        }
    }

    private static func cards(_ entries: [LibraryEntryInfo]) -> [LibraryEntryInfo] {
        Array(entries.filter { $0.kind == "Album" }.prefix(60))
    }

    private func entryBadges(_ entry: LibraryEntryInfo) -> SourceBadges {
        engine.badges(.album, entry.id)
    }

    private func entryCard(_ entry: LibraryEntryInfo, badged: Bool) -> some View {
        let album = AlbumInfo(id: entry.id, title: entry.title, artist: entry.subtitle, imageId: entry.imageId, year: nil)
        return NavigationLink(value: album) {
            MediaCard(imageId: entry.imageId, title: entry.title, subtitle: entry.subtitle, badges: badged ? entryBadges(entry) : nil)
        }
        .buttonStyle(.plain)
        .menu(.album(album))
    }
}
