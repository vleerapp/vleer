import SwiftUI
import VleerKit

struct AlbumDetailView: View {
    @Environment(Engine.self) private var engine
    let album: AlbumInfo
    @State private var loaded: AlbumPage?
    @State private var apple: CatalogAlbumPage?
    @State private var filled: [AlbumTrack]?

    private var tracks: [AlbumTrack]? {
        apple == nil ? nil : filled
    }

    private var found: CatalogItem? {
        tracks == nil ? nil : apple?.album
    }

    private var page: AlbumPage {
        loaded ?? engine.page("album:\(album.id)", AlbumPage.load(album.id))
    }

    private var songs: [SongInfo] { page.songs }
    private var details: AlbumDetails? { page.details }

    private var current: AlbumInfo {
        page.info ?? album
    }

    private var artistNames: [String] {
        if let artists = details?.artists, !artists.isEmpty {
            return artists
        }
        return (current.artist ?? "").components(separatedBy: ", ").filter { !$0.isEmpty }
    }

    private var subtitle: String {
        var parts: [String] = []
        if let year = found?.year ?? current.year, !year.isEmpty {
            parts.append(year)
        }
        let count = tracks?.count ?? songs.count
        parts.append("\(count) \(count == 1 ? "song" : "songs")")
        let total = tracks?.reduce(0) { $0 + $1.durationMs } ?? songs.reduce(0) { $0 + Int($1.durationMs) }
        if total > 0 {
            parts.append(formatTotalDuration(milliseconds: total))
        }
        let genres: [String] = found.flatMap { $0.genres.isEmpty ? nil : $0.genres } ?? details?.genres ?? []
        if !genres.isEmpty {
            parts.append(genres.joined(separator: ", "))
        }
        let missing = tracks?.filter { $0.missingItem != nil }.count ?? 0
        if missing > 0 {
            parts.append("\(missing) not in your library")
        }
        return parts.joined(separator: " · ")
    }

    var body: some View {
        SongCollectionView(
            songs: songs,
            sortable: false,
            more: .album(current),
            onRemoved: { engine.pop() },
            tracks: tracks
        ) {
            DetailHeader(
                imageId: found?.artwork ?? current.imageId,
                title: current.title,
                artist: artistNames.first,
                artistNames: artistNames,
                subtitle: subtitle,
                badges: engine.badges(.album, album.id, apple: found != nil)
            )
        }
        .task(id: engine.libraryVersion) {
            loaded = await engine.refreshPage("album:\(album.id)", AlbumPage.load(album.id))
        }
        .task(id: engine.catalogSource?.id) {
            guard engine.catalogSource != nil else {
                apple = nil
                return
            }
            let next = await engine.libraryAlbumPage(album.id)
            if !Task.isCancelled {
                apple = next
            }
        }
        .task(id: AlbumFillKey(page: apple, library: engine.libraryVersion)) {
            guard let apple else {
                filled = nil
                return
            }
            let next = await engine.filledAlbum(album.id, page: apple)
            if !Task.isCancelled {
                filled = next
            }
        }
    }
}

private struct AlbumFillKey: Equatable {
    let page: CatalogAlbumPage?
    let library: Int
}

struct AlbumPage: Sendable {
    let songs: [SongInfo]
    let details: AlbumDetails?
    let info: AlbumInfo?

    static func load(_ id: String) -> @Sendable (VleerCore) -> AlbumPage {
        { core in
            AlbumPage(
                songs: (try? core.albumSongs(albumId: id)) ?? [],
                details: try? core.albumDetails(albumId: id),
                info: (try? core.albumInfo(albumId: id)) ?? nil
            )
        }
    }
}

struct CatalogPageView: View {
    @Environment(Engine.self) private var engine
    let item: CatalogItem
    @State private var resolved: LibraryPage??

    var body: some View {
        let owned = resolved ?? engine.catalogOwned(item)
        Group {
            switch owned {
            case .album(let album)?:
                AlbumDetailView(album: album)
            case .artist(let artist)?:
                ArtistDetailView(artist: artist)
            case nil:
                CatalogRemoteView(item: item)
            }
        }
        .onAppear {
            if resolved == nil {
                resolved = .some(owned)
            }
        }
    }
}

struct CatalogRemoteView: View {
    @Environment(Engine.self) private var engine
    let item: CatalogItem
    @State private var loaded: [CatalogItem]?
    @State private var artist: CatalogArtistPage?
    @State private var failed = false

    private var status: String? {
        if failed { return "Could not load this page" }
        return loaded == nil && artist == nil ? "Loading..." : nil
    }

    var body: some View {
        Group {
            if item.kind == .artist {
                CatalogArtistView(item: item, page: artist, status: status)
            } else {
                CatalogSongsView(item: item, items: loaded ?? [], status: status)
            }
        }
        .task(id: engine.catalogSource?.id) {
            guard engine.catalogSource != nil else { return }
            failed = false
            do {
                if item.kind == .artist {
                    artist = try await engine.catalogArtist(item)
                } else {
                    loaded = try await engine.catalogTracks(item)
                }
            } catch {
                failed = !Task.isCancelled
            }
        }
    }
}

struct CatalogSongsView: View {
    @Environment(Engine.self) private var engine
    let item: CatalogItem
    let items: [CatalogItem]
    let status: String?
    @State private var tracks: [AlbumTrack] = []

    private var subtitle: String {
        var parts: [String] = []
        if item.kind == .album {
            if let year = item.year, !year.isEmpty {
                parts.append(year)
            }
        } else if !item.artist.isEmpty {
            parts.append(item.artist)
        }
        parts.append(status ?? "\(items.count) \(items.count == 1 ? "song" : "songs")")
        let total = items.reduce(0) { $0 + Int($1.durationMs) }
        if total > 0 {
            parts.append(formatTotalDuration(milliseconds: total))
        }
        if !item.genres.isEmpty {
            parts.append(item.genres.joined(separator: ", "))
        }
        return parts.joined(separator: " · ")
    }

    private var credits: [CatalogCredit] {
        guard item.kind == .album, !items.isEmpty || !item.artists.isEmpty else { return [] }
        return catalogCredits(item: item, tracks: items)
    }

    var body: some View {
        List {
            VStack(spacing: 16) {
                DetailHeader(
                    imageId: item.artwork,
                    title: item.title,
                    subtitle: subtitle,
                    badges: engine.catalogBadges
                )
                if !credits.isEmpty {
                    VStack(spacing: Theme.gapSmall) {
                        ForEach(Array(credits.enumerated()), id: \.offset) { _, credit in
                            Button {
                                engine.openArtist(credit.name)
                            } label: {
                                NavigationRow(imageId: credit.artwork, showsArt: true, title: credit.name, circular: true)
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
                PlayShuffleBar(
                    onPlay: { engine.playTracks(tracks) },
                    onShuffle: { engine.playTracks(tracks, shuffled: true) }
                )
                .disabled(tracks.isEmpty)
            }
            .barRow(bottom: Theme.gap)

            TrackRows(tracks: tracks)
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .screenBackground()
        .navigationBarTitleDisplayMode(.inline)
        .task(id: CatalogRowsKey(items: items, library: engine.libraryVersion)) {
            let matched = await engine.matched(items)
            if !Task.isCancelled {
                tracks = matched
            }
        }
    }
}

struct CatalogRowsKey: Equatable {
    let items: [CatalogItem]
    let library: Int
}
