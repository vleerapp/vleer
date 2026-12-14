import SwiftUI
import VleerKit

struct GenreDetailView: View {
    @Environment(Engine.self) private var engine
    let genre: GenreInfo
    @State private var fresh: [SongInfo]?

    private var songs: [SongInfo] {
        fresh ?? engine.page("genre:\(genre.id)", GenreDetailView.load(genre.id))
    }

    static func load(_ id: String) -> @Sendable (VleerCore) -> [SongInfo] {
        { core in (try? core.genreSongs(genreId: id)) ?? [] }
    }

    private var subtitle: String {
        let count = songs.count
        let noun = count == 1 ? "song" : "songs"
        let total = songs.reduce(0) { $0 + Int($1.durationMs) }
        return total > 0 ? "\(count) \(noun) · \(formatTotalDuration(milliseconds: total))" : "\(count) \(noun)"
    }

    var body: some View {
        SongCollectionView(songs: songs, more: .genre(genre), sortStoreKey: "genreSongs") {
            DetailHeader(imageId: genre.imageId, title: genre.name, subtitle: subtitle)
        }
        .task(id: engine.libraryRefresh) {
            fresh = await engine.refreshPage("genre:\(genre.id)", GenreDetailView.load(genre.id))
        }
    }
}
