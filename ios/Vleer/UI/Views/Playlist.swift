import SwiftUI
import VleerKit

struct PlaylistDetailView: View {
    @Environment(Engine.self) private var engine
    let playlist: PlaylistInfo
    @State private var loaded: PlaylistPage?

    private var page: PlaylistPage {
        loaded ?? engine.page("playlist:\(playlist.id)", PlaylistPage.load(playlist.id))
    }

    private var songs: [SongInfo] { page.songs }

    private var current: PlaylistInfo {
        page.info ?? playlist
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
            DetailHeader(
                imageId: current.imageId,
                title: current.name,
                subtitle: playlistSubtitle,
                badges: engine.badges(.playlist, playlist.id)
            )
        }
        .task(id: engine.libraryVersion) {
            loaded = await engine.refreshPage("playlist:\(playlist.id)", PlaylistPage.load(playlist.id))
        }
    }
}

struct PlaylistPage: Sendable {
    let songs: [SongInfo]
    let info: PlaylistInfo?

    static func load(_ id: String) -> @Sendable (VleerCore) -> PlaylistPage {
        { core in
            PlaylistPage(
                songs: (try? core.playlistSongs(playlistId: id)) ?? [],
                info: (try? core.playlistInfo(playlistId: id)) ?? nil
            )
        }
    }
}
