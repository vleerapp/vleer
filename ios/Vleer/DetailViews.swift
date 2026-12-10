import SwiftUI
import VleerKit

struct SongCollectionView<Header: View>: View {
    @Environment(Engine.self) private var engine
    let songs: [SongInfo]
    var sortable = true
    var playlistId: String?
    var showsPlayBar = true
    var more: MenuTarget?
    var onRemoved: (() -> Void)?
    var keys: [SortKey] = [.dateAdded, .name, .artist, .album, .releaseDate]
    var sortStoreKey: String?
    @ViewBuilder let header: () -> Header

    @State private var shown: [SongInfo] = []
    @State private var ranks: [String: Int] = [:]
    @State private var dates: [String: String] = [:]
    @State private var order: SortOrder

    init(
        songs: [SongInfo],
        sortable: Bool = true,
        playlistId: String? = nil,
        showsPlayBar: Bool = true,
        more: MenuTarget? = nil,
        onRemoved: (() -> Void)? = nil,
        keys: [SortKey] = [.dateAdded, .name, .artist, .album, .releaseDate],
        sortStoreKey: String? = nil,
        @ViewBuilder header: @escaping () -> Header
    ) {
        self.songs = songs
        self.sortable = sortable
        self.playlistId = playlistId
        self.showsPlayBar = showsPlayBar
        self.more = more
        self.onRemoved = onRemoved
        self.keys = keys
        self.sortStoreKey = sortStoreKey
        self.header = header
        let fallback = keys.first.map { SortOrder(key: $0, ascending: $0.startsAscending) } ?? SortOrder()
        _order = State(initialValue: sortStoreKey.map { SortOrder.stored($0, fallback: fallback) } ?? fallback)
    }

    private var displayed: [SongInfo] {
        sortable ? shown : songs
    }

    var body: some View {
        List {
            VStack(spacing: 16) {
                header()
                if showsPlayBar {
                    PlayShuffleBar(
                        onPlay: { engine.play(displayed, startingAt: 0) },
                        onShuffle: { engine.shuffle(displayed) }
                    )
                    .disabled(songs.isEmpty)
                } else {
                    SectionTitle(title: "Songs")
                }
            }
            .barRow(bottom: 12)

            ForEach(Array(displayed.enumerated()), id: \.offset) { index, song in
                SongRow(song: song, queue: displayed, index: index, playlistId: playlistId, topSeparator: true)
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .screenBackground()
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItemGroup(placement: .topBarTrailing) {
                if sortable {
                    SortMenuButton(order: $order, keys: keys, storeKey: sortStoreKey)
                }
                if let more {
                    MoreMenuButton(target: more, onRemoved: onRemoved)
                }
            }
        }
        .sortedTask(songs, order: order, ranks: ranks, dates: dates, into: $shown)
        .task(id: engine.libraryVersion) {
            if sortable {
                ranks = await engine.addedRanks()
                dates = await engine.songDates()
            }
        }
    }
}

extension DetailHeader {
    func artistText(_ value: String) -> some View {
        Text(value)
            .font(Theme.titleRegular)
            .foregroundStyle(Theme.text)
            .multilineTextAlignment(.center)
    }
}

struct DetailHeader: View {
    let imageId: String?
    let title: String
    var artist: String?
    var artistNames: [String] = []
    var subtitle: String?
    var circular = false

    var body: some View {
        VStack(spacing: 16) {
            CoverView(imageId: imageId, size: 240, circular: circular)
            VStack(spacing: 4) {
                Text(title)
                    .font(Theme.title)
                    .foregroundStyle(Theme.text)
                    .multilineTextAlignment(.center)
                if let artist, !artist.isEmpty {
                    if artistNames.isEmpty {
                        artistText(artist)
                    } else {
                        ArtistLink(names: artistNames) { artistText(artist) }
                    }
                }
                if let subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .font(Theme.itemSubtitle)
                        .foregroundStyle(Theme.textSecondary)
                        .multilineTextAlignment(.center)
                }
            }
        }
        .frame(maxWidth: .infinity)
    }
}

struct ArtistLink<Label: View>: View {
    @Environment(Engine.self) private var engine
    let names: [String]
    @ViewBuilder let label: () -> Label

    var body: some View {
        if names.count == 1, let name = names.first {
            Button {
                open(name)
            } label: {
                label()
            }
            .buttonStyle(.plain)
        } else {
            Menu {
                ForEach(names, id: \.self) { name in
                    Button {
                        open(name)
                    } label: {
                        MenuLabel(name, "artist")
                    }
                }
            } label: {
                label()
            }
            .menuStyle(.button)
            .buttonStyle(.plain)
        }
    }

    private func open(_ name: String) {
        if let artist = engine.core.artistByName(name: name) {
            engine.push(artist)
        }
    }
}

func formatTotalDuration(milliseconds: Int) -> String {
    let total = max(0, milliseconds / 1000)
    let hours = total / 3600
    let minutes = (total % 3600) / 60
    let seconds = total % 60
    if hours > 0 {
        return "\(hours)h \(minutes)m"
    }
    return "\(minutes)m \(seconds)s"
}

struct AlbumDetailView: View {
    @Environment(Engine.self) private var engine
    let album: AlbumInfo
    @State private var songs: [SongInfo] = []
    @State private var details: AlbumDetails?
    @State private var info: AlbumInfo?

    private var current: AlbumInfo {
        info ?? album
    }

    private var artistNames: [String] {
        if let artists = details?.artists, !artists.isEmpty {
            return artists
        }
        return (current.artist ?? "").components(separatedBy: ", ").filter { !$0.isEmpty }
    }

    private var subtitle: String {
        var parts: [String] = []
        if let year = current.year, !year.isEmpty {
            parts.append(year)
        }
        let noun = songs.count == 1 ? "song" : "songs"
        parts.append("\(songs.count) \(noun)")
        let total = songs.reduce(0) { $0 + Int($1.durationMs) }
        if total > 0 {
            parts.append(formatTotalDuration(milliseconds: total))
        }
        if let genres = details?.genres, !genres.isEmpty {
            parts.append(genres.joined(separator: ", "))
        }
        return parts.joined(separator: " · ")
    }

    var body: some View {
        SongCollectionView(songs: songs, sortable: false, more: .album(current), onRemoved: { engine.pop() }) {
            DetailHeader(
                imageId: current.imageId,
                title: current.title,
                artist: artistNames.joined(separator: ", "),
                artistNames: artistNames,
                subtitle: subtitle
            )
        }
        .task {
            let core = engine.core
            let id = album.id
            songs = (try? await Task.detached { try core.albumSongs(albumId: id) }.value) ?? []
            details = try? await Task.detached { try core.albumDetails(albumId: id) }.value
            info = (try? await Task.detached { try core.albumInfo(albumId: id) }.value) ?? nil
        }
    }
}

struct ArtistDetailView: View {
    @Environment(Engine.self) private var engine
    let artist: ArtistInfo
    @State private var songs: [SongInfo] = []
    @State private var albums: [AlbumInfo] = []

    private var stats: String {
        let songNoun = songs.count == 1 ? "song" : "songs"
        let albumNoun = albums.count == 1 ? "album" : "albums"
        return "\(songs.count) \(songNoun) · \(albums.count) \(albumNoun)"
    }

    var body: some View {
        SongCollectionView(songs: songs, showsPlayBar: false, more: .artist(artist), sortStoreKey: "artistSongs") {
            VStack(spacing: Theme.section) {
                DetailHeader(imageId: artist.imageId, title: artist.name, subtitle: stats, circular: true)
                if !albums.isEmpty {
                    VStack(alignment: .leading, spacing: Theme.gap) {
                        SectionTitle(title: "Albums")
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(alignment: .top, spacing: Theme.gap) {
                                ForEach(albums) { album in
                                    NavigationLink(value: album) {
                                        MediaCard(imageId: album.imageId, title: album.title, subtitle: album.year, width: 130)
                                    }
                                    .buttonStyle(.plain)
                                    .menu(.album(album))
                                }
                            }
                            .scrollTargetLayout()
                        }
                        .contentMargins(.horizontal, Theme.margin, for: .scrollContent)
                        .scrollTargetBehavior(.viewAligned(limitBehavior: .never))
                        .padding(.horizontal, -Theme.margin)
                    }
                }
            }
            .padding(.bottom, Theme.gap)
        }
        .task {
            let core = engine.core
            let id = artist.id
            songs = (try? await Task.detached { try core.artistSongs(artistId: id) }.value) ?? []
            albums = (try? await Task.detached { try core.artistAlbums(artistId: id, appearsOn: false) }.value) ?? []
        }
    }
}

struct PlaylistDetailView: View {
    @Environment(Engine.self) private var engine
    let playlist: PlaylistInfo
    @State private var songs: [SongInfo] = []

    private var playlistSubtitle: String {
        let count = songs.isEmpty ? Int(playlist.songCount) : songs.count
        let total = songs.reduce(0) { $0 + Int($1.durationMs) }
        let noun = count == 1 ? "song" : "songs"
        return total > 0 ? "\(count) \(noun) · \(formatTotalDuration(milliseconds: total))" : "\(count) \(noun)"
    }

    var body: some View {
        SongCollectionView(
            songs: songs,
            playlistId: playlist.id,
            more: .playlist(playlist),
            onRemoved: { engine.pop() },
            keys: [.playlistOrder, .dateAdded, .name, .artist, .album, .releaseDate],
            sortStoreKey: "playlistSongs"
        ) {
            DetailHeader(imageId: playlist.imageId, title: playlist.name, subtitle: playlistSubtitle)
        }
        .task {
            let core = engine.core
            let id = playlist.id
            songs = (try? await Task.detached { try core.playlistSongs(playlistId: id) }.value) ?? []
        }
    }
}

struct GenreDetailView: View {
    @Environment(Engine.self) private var engine
    let genre: GenreInfo
    @State private var songs: [SongInfo] = []
    @State private var loaded = false

    private var subtitle: String {
        let count = loaded ? songs.count : Int(genre.songCount)
        let noun = count == 1 ? "song" : "songs"
        let total = songs.reduce(0) { $0 + Int($1.durationMs) }
        return loaded && total > 0 ? "\(count) \(noun) · \(formatTotalDuration(milliseconds: total))" : "\(count) \(noun)"
    }

    var body: some View {
        SongCollectionView(songs: songs, more: .genre(genre), sortStoreKey: "genreSongs") {
            DetailHeader(imageId: genre.imageId, title: genre.name, subtitle: subtitle)
        }
        .task {
            let core = engine.core
            let id = genre.id
            songs = (try? await Task.detached { try core.genreSongs(genreId: id) }.value) ?? []
            loaded = true
        }
    }
}
