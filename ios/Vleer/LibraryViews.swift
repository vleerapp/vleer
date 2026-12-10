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
            recent = entries.filter { $0.kind != "Song" }.prefix(60).map { $0 }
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
            NavigationLink(value: GenreInfo(id: entry.id, name: entry.title, imageId: entry.imageId, songCount: 0)) {
                MediaCard(imageId: entry.imageId, title: entry.title, subtitle: "Genre")
            }
            .buttonStyle(.plain)
            .menu(.genre(GenreInfo(id: entry.id, name: entry.title, imageId: entry.imageId, songCount: 0)))
        }
    }
}

struct SongsView: View {
    @Environment(Engine.self) private var engine
    @State private var songs: [SongInfo] = []
    @State private var shown: [SongInfo] = []
    @State private var ranks: [String: Int] = [:]
    @State private var dates: [String: String] = [:]
    @State private var order = SortOrder.stored("songs")
    @State private var query = ""

    private var visible: [SongInfo] {
        let text = query.trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return shown }
        return shown.filter {
            $0.title.localizedCaseInsensitiveContains(text) || $0.artist.localizedCaseInsensitiveContains(text)
        }
    }

    var body: some View {
        let rows = visible
        SearchableScroll(
            query: $query,
            prompt: "Search songs",
            letters: order.letters(rows),
            descending: !order.ascending
        ) {
            RootTitle(title: "Songs")
                .padding(.horizontal, Theme.margin)
                .padding(.vertical, Theme.gapSmall)
        } content: {

            if songs.isEmpty {
                EmptyState(icon: "songs", title: "No songs yet", message: "Add a server in Settings.")
            } else {
                LibraryPlayShuffleBar(
                    onPlay: { engine.play(rows, startingAt: 0) },
                    onShuffle: { engine.shuffle(rows) }
                )
                .padding(.horizontal, Theme.margin)
                .padding(.top, Theme.gapSmall)
                .padding(.bottom, 12)
                .disabled(rows.isEmpty)

                ForEach(Array(order.groups(rows).enumerated()), id: \.offset) { _, group in
                    if let letter = group.letter {
                        LetterHeader(letter: letter)
                    }
                    ForEach(group.items, id: \.index) { entry in
                        SongRow(song: entry.item, queue: rows, index: entry.index, dotsColor: Theme.text, inList: false)
                    }
                }
            }
        }
        .screenBackground()
        .pageTitle("Songs")
        .sortMenu($order, keys: [.dateAdded, .name, .artist, .album, .releaseDate], storeKey: "songs")
        .sortedTask(songs, order: order, ranks: ranks, dates: dates, into: $shown)
        .task(id: engine.libraryVersion) {
            let core = engine.core
            songs = (try? await Task.detached {
                try core.songs(query: nil, order: .default, ascending: true, offset: 0, limit: 20000)
            }.value) ?? []
            ranks = await engine.addedRanks()
            dates = await engine.songDates()
        }
    }
}

struct AlbumsView: View {
    @Environment(Engine.self) private var engine
    @State private var albums: [AlbumInfo] = []
    @State private var shown: [AlbumInfo] = []
    @State private var ranks: [String: Int] = [:]
    @State private var order = SortOrder.stored("albums")
    @State private var query = ""

    private var visible: [AlbumInfo] {
        let text = query.trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return shown }
        return shown.filter {
            $0.title.localizedCaseInsensitiveContains(text) || ($0.artist ?? "").localizedCaseInsensitiveContains(text)
        }
    }

    var body: some View {
        SearchableScroll(
            query: $query,
            prompt: "Search albums",
            letters: order.letters(visible),
            descending: !order.ascending
        ) {
            RootTitle(title: "Albums")
                .padding(.horizontal, Theme.margin)
                .padding(.vertical, Theme.gapSmall)
        } content: {
            LibraryPlayShuffleBar(
                onPlay: { engine.playLibrary(shuffled: false, order: .album) },
                onShuffle: { engine.playLibrary(shuffled: true) }
            )
            .padding(.horizontal, Theme.margin)
            .padding(.top, Theme.gapSmall)
            .padding(.bottom, Theme.gap)
            ForEach(Array(order.groups(visible).enumerated()), id: \.offset) { _, group in
                if let letter = group.letter {
                    LetterHeader(letter: letter)
                }
                LazyVGrid(columns: Theme.gridColumns, spacing: Theme.gap) {
                    ForEach(group.items, id: \.index) { entry in
                        NavigationLink(value: entry.item) {
                            MediaCard(imageId: entry.item.imageId, title: entry.item.title, subtitle: entry.item.artist)
                        }
                        .buttonStyle(.plain)
                        .menu(.album(entry.item))
                    }
                }
                .padding(.horizontal, Theme.margin)
            }
        }
        .screenBackground()
        .pageTitle("Albums")
        .sortMenu($order, keys: [.dateAdded, .name, .artist, .releaseDate], storeKey: "albums")
        .sortedTask(albums, order: order, ranks: ranks, into: $shown)
        .task(id: engine.libraryVersion) {
            let core = engine.core
            albums = (try? await Task.detached { try core.albums(query: "", offset: 0, limit: 20000) }.value) ?? []
            ranks = await engine.addedRanks()
        }
    }
}

struct ArtistsView: View {
    @Environment(Engine.self) private var engine
    @State private var artists: [ArtistInfo] = []
    @State private var shown: [ArtistInfo] = []
    @State private var ranks: [String: Int] = [:]
    @State private var order = SortOrder.stored("artists")
    @State private var query = ""

    private var visible: [ArtistInfo] {
        let text = query.trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return shown }
        return shown.filter { $0.name.localizedCaseInsensitiveContains(text) }
    }

    var body: some View {
        SearchableScroll(
            query: $query,
            prompt: "Search artists",
            letters: order.letters(visible),
            descending: !order.ascending
        ) {
            RootTitle(title: "Artists")
                .padding(.horizontal, Theme.margin)
                .padding(.vertical, Theme.gapSmall)
        } content: {

            ForEach(Array(order.groups(visible).enumerated()), id: \.offset) { _, group in
                if let letter = group.letter {
                    LetterHeader(letter: letter)
                }
                ForEach(group.items, id: \.index) { entry in
                    NavigationLink(value: entry.item) {
                        NavigationRow(imageId: entry.item.imageId, showsArt: true, title: entry.item.name, circular: true)
                            .padding(.horizontal, Theme.margin)
                            .padding(.vertical, 4)
                    }
                    .buttonStyle(.plain)
                    .menu(.artist(entry.item))
                }
            }
        }
        .screenBackground()
        .pageTitle("Artists")
        .sortMenu($order, keys: [.dateAdded, .name], storeKey: "artists")
        .sortedTask(artists, order: order, ranks: ranks, into: $shown)
        .task(id: engine.libraryVersion) {
            let core = engine.core
            artists = (try? await Task.detached { try core.artists(query: "", offset: 0, limit: 20000) }.value) ?? []
            ranks = await engine.addedRanks()
        }
    }
}

struct PlaylistsView: View {
    @Environment(Engine.self) private var engine
    @State private var playlists: [PlaylistInfo] = []
    @State private var shown: [PlaylistInfo] = []
    @State private var ranks: [String: Int] = [:]
    @State private var order = SortOrder.stored("playlists")
    @State private var query = ""

    private var visible: [PlaylistInfo] {
        let text = query.trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return shown }
        return shown.filter { $0.name.localizedCaseInsensitiveContains(text) }
    }

    var body: some View {
        SearchableScroll(
            query: $query,
            prompt: "Search playlists",
            letters: order.letters(visible),
            descending: !order.ascending
        ) {
            RootTitle(title: "Playlists")
                .padding(.horizontal, Theme.margin)
                .padding(.vertical, Theme.gapSmall)
        } content: {
            ForEach(Array(order.groups(visible).enumerated()), id: \.offset) { _, group in
                if let letter = group.letter {
                    LetterHeader(letter: letter)
                }
                LazyVGrid(columns: Theme.gridColumns, spacing: Theme.gap) {
                    ForEach(group.items, id: \.index) { entry in
                        NavigationLink(value: entry.item) {
                            MediaCard(imageId: entry.item.imageId, title: entry.item.name, subtitle: "\(entry.item.songCount) songs")
                        }
                        .buttonStyle(.plain)
                        .menu(.playlist(entry.item))
                    }
                }
                .padding(.horizontal, Theme.margin)
                .padding(.top, Theme.gapSmall)
            }
        }
        .screenBackground()
        .pageTitle("Playlists")
        .sortMenu($order, keys: [.dateAdded, .name], storeKey: "playlists")
        .sortedTask(playlists, order: order, ranks: ranks, into: $shown)
        .task(id: engine.libraryVersion) {
            let core = engine.core
            playlists = (try? await Task.detached { try core.playlists(query: "", offset: 0, limit: 20000) }.value) ?? []
            ranks = await engine.addedRanks()
        }
    }
}

struct GenresView: View {
    @Environment(Engine.self) private var engine
    @State private var genres: [GenreInfo] = []
    @State private var shown: [GenreInfo] = []
    @State private var ranks: [String: Int] = [:]
    @State private var order = SortOrder.stored("genres")
    @State private var query = ""

    private var visible: [GenreInfo] {
        let text = query.trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return shown }
        return shown.filter { $0.name.localizedCaseInsensitiveContains(text) }
    }

    var body: some View {
        SearchableScroll(
            query: $query,
            prompt: "Search genres",
            letters: order.letters(visible),
            descending: !order.ascending
        ) {
            RootTitle(title: "Genres")
                .padding(.horizontal, Theme.margin)
                .padding(.vertical, Theme.gapSmall)
        } content: {
            ForEach(Array(order.groups(visible).enumerated()), id: \.offset) { _, group in
                if let letter = group.letter {
                    LetterHeader(letter: letter)
                }
                LazyVGrid(columns: Theme.gridColumns, spacing: Theme.gap) {
                    ForEach(group.items, id: \.index) { entry in
                        NavigationLink(value: entry.item) {
                            MediaCard(imageId: entry.item.imageId, title: entry.item.name, subtitle: "\(entry.item.songCount) songs")
                        }
                        .buttonStyle(.plain)
                        .menu(.genre(entry.item))
                    }
                }
                .padding(.horizontal, Theme.margin)
                .padding(.top, Theme.gapSmall)
            }
        }
        .screenBackground()
        .pageTitle("Genres")
        .sortMenu($order, keys: [.dateAdded, .name], storeKey: "genres")
        .sortedTask(genres, order: order, ranks: ranks, into: $shown)
        .task(id: engine.libraryVersion + engine.coversVersion) {
            let core = engine.core
            genres = (try? await Task.detached { try core.genres(query: "") }.value) ?? []
            ranks = await engine.addedRanks()
        }
    }
}
