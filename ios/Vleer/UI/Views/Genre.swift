import SwiftUI
import VleerKit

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
