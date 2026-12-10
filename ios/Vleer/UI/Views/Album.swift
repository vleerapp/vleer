import SwiftUI
import VleerKit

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
                artist: artistNames.first,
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
