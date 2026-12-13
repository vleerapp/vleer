import SwiftUI
import VleerKit

struct AlbumDetailView: View {
    @Environment(Engine.self) private var engine
    let album: AlbumInfo
    @State private var loaded: AlbumPage?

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
                artist: artistNames.first,
                artistNames: artistNames,
                subtitle: subtitle
            )
        }
        .task(id: engine.libraryRefresh) {
            loaded = await engine.refreshPage("album:\(album.id)", AlbumPage.load(album.id))
        }
    }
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
