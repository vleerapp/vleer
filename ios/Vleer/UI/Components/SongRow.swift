import SwiftUI
import VleerKit

struct SongRow: View {
    @Environment(Engine.self) private var engine
    let song: SongInfo
    let queue: [SongInfo]
    let index: Int
    var playlistId: String?
    var topSeparator = false
    var dotsColor = Theme.textMuted
    var inList = true

    var body: some View {
        HStack(spacing: Theme.gap) {
            Button {
                engine.play(queue, startingAt: index)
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
                            .font(Theme.itemTitle)
                            .foregroundStyle(Theme.text)
                            .lineLimit(1)
                        Text(song.artist)
                            .font(Theme.itemSubtitle)
                            .foregroundStyle(Theme.textSecondary)
                            .lineLimit(1)
                    }
                    Spacer(minLength: Theme.gapSmall)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            SongDownloadStatus(songId: song.id)
            Menu {
                MenuItems(target: .song(song, playlistId: playlistId))
            } label: {
                DIcon(name: "dots", color: dotsColor)
                    .frame(width: Theme.icon + Theme.gapSmall, height: Theme.rowArt)
                    .contentShape(Rectangle())
            }
        }
        .padding(.vertical, 4)
        .overlay(alignment: .top) {
            if topSeparator && index == 0 {
                Rectangle()
                    .fill(Theme.elementHover)
                    .frame(height: 1)
                    .padding(.leading, Theme.rowArt + Theme.gap)
            }
        }
        .overlay(alignment: .bottom) {
            if index < queue.count - 1 {
                Rectangle()
                    .fill(Theme.elementHover)
                    .frame(height: 1)
                    .padding(.leading, Theme.rowArt + Theme.gap)
            }
        }
        .menu(.song(song, playlistId: playlistId))
        .padding(.horizontal, inList ? 0 : Theme.margin)
        .listRowBackground(Theme.background)
        .listRowSeparator(.hidden)
        .listRowInsets(EdgeInsets(top: 0, leading: Theme.margin, bottom: 0, trailing: Theme.margin))
    }

    private var isCurrent: Bool {
        engine.player.current?.id == song.id
    }
}
