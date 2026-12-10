import SwiftUI
import VleerKit

struct PlaylistDetailView: View {
    @Environment(Engine.self) private var engine
    let playlist: PlaylistInfo
    @State private var songs: [SongInfo] = []
    @State private var info: PlaylistInfo?

    private var current: PlaylistInfo {
        info ?? playlist
    }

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
            more: .playlist(current),
            onRemoved: { engine.pop() },
            keys: [.playlistOrder, .dateAdded, .name, .artist, .album, .releaseDate],
            sortStoreKey: "playlistSongs"
        ) {
            VStack(spacing: 0) {
                StatusList()
                DetailHeader(imageId: current.imageId, title: current.name, subtitle: playlistSubtitle)
            }
        }
        .task(id: engine.libraryVersion) {
            let core = engine.core
            let id = playlist.id
            songs = (try? await Task.detached { try core.playlistSongs(playlistId: id) }.value) ?? []
            info = (try? await Task.detached { try core.playlistInfo(playlistId: id) }.value) ?? nil
        }
    }
}
