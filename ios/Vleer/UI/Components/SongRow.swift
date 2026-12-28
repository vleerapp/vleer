import SwiftUI
import VleerKit

struct SongRow: View {
    @Environment(Engine.self) private var engine
    let song: SongInfo
    let queue: [SongInfo]
    let index: Int
    var playlistId: String?
    var topSeparator = false
    var inList = true
    var remote = false
    var onApple = false
    var place: (row: Int, rows: Int)?
    var missing: CatalogItem?
    var play: (() -> Void)?

    var body: some View {
        HStack(spacing: Theme.gap) {
            Button {
                if let play {
                    play()
                } else if remote {
                    engine.unavailable()
                } else {
                    engine.play(queue, startingAt: index)
                }
            } label: {
                HStack(spacing: Theme.gap) {
                    CoverView(imageId: song.imageId, size: Theme.rowArt)
                        .overlay {
                            if isCurrent {
                                PlayingBars(side: Theme.rowArt)
                            }
                        }
                    VStack(alignment: .leading, spacing: 3) {
                        Text(song.title)
                            .font(Theme.body)
                            .foregroundStyle(Theme.text)
                            .lineLimit(1)
                        BadgedLine(
                            text: song.artist,
                            sources: remote ? engine.catalogBadges : engine.badges(.song, song.id, apple: onApple)
                        )
                    }
                    Spacer(minLength: Theme.gapSmall)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if !remote {
                SongDownloadStatus(songId: song.id)
            }
            if let menuTarget {
                Menu {
                    engine.menuItems(menuTarget)
                } label: {
                    DIcon(name: "dots", color: Theme.textSecondary)
                        .frame(width: Theme.icon + Theme.gapSmall, height: Theme.rowArt)
                        .contentShape(Rectangle())
                }
            } else {
                Color.clear
                    .frame(width: Theme.icon + Theme.gapSmall, height: Theme.rowArt)
            }
        }
        .padding(.vertical, 4)
        .overlay(alignment: .top) {
            if topSeparator && (place?.row ?? index) == 0 {
                Rectangle()
                    .fill(Theme.elementHover)
                    .frame(height: 1)
                    .padding(.leading, Theme.rowArt + Theme.gap)
            }
        }
        .overlay(alignment: .bottom) {
            if (place?.row ?? index) < (place?.rows ?? queue.count) - 1 {
                Rectangle()
                    .fill(Theme.elementHover)
                    .frame(height: 1)
                    .padding(.leading, Theme.rowArt + Theme.gap)
            }
        }
        .menu(menuTarget)
        .padding(.horizontal, inList ? 0 : Theme.margin)
        .listRowBackground(Theme.background)
        .listRowSeparator(.hidden)
        .listRowInsets(EdgeInsets(top: 0, leading: Theme.margin, bottom: 0, trailing: Theme.margin))
    }

    private var menuTarget: MenuTarget? {
        guard remote else { return .song(song, playlistId: playlistId) }
        return missing.map { MenuTarget.missing($0) }
    }

    private var isCurrent: Bool {
        engine.player.current?.id == (remote ? "catalog:\(song.id)" : song.id)
    }
}

struct TrackRows: View {
    let tracks: [AlbumTrack]

    var body: some View {
        ForEach(tracks.indices, id: \.self) { index in
            TrackRowAt(tracks: tracks, index: index, place: (row: index, rows: tracks.count))
        }
    }
}

struct TrackRowAt: View {
    @Environment(Engine.self) private var engine
    let tracks: [AlbumTrack]
    let index: Int
    let place: (row: Int, rows: Int)

    var body: some View {
        let owned = tracks.compactMap(\.ownedSong)
        let position = tracks.prefix(index).filter { $0.ownedSong != nil }.count
        switch tracks[index] {
        case .owned(let song, let onApple):
            SongRow(
                song: song,
                queue: owned,
                index: position,
                topSeparator: true,
                onApple: onApple,
                place: place,
                play: { engine.playTracks(tracks, startingAt: index) }
            )
        case .missing(let item):
            SongRow(
                song: item.stub,
                queue: owned,
                index: position,
                topSeparator: true,
                remote: true,
                place: place,
                missing: item,
                play: { engine.playTracks(tracks, startingAt: index) }
            )
        }
    }
}
