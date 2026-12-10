import SwiftUI
import VleerKit

extension EdgeInsets {
    static let row = EdgeInsets(top: 4, leading: Theme.margin, bottom: 4, trailing: Theme.margin)
}

extension View {
    func rootTitle(_ title: String) -> some View {
        self
            .navigationBarTitleDisplayMode(.inline)
            .ignoresSafeArea(.container, edges: .top)
            .contentMargins(.top, TitleMetrics.safeTop, for: .scrollContent)
            .scrollEdgeEffectHidden(true, for: .top)
    }

    func listRow() -> some View {
        self
            .listRowBackground(Theme.background)
            .listRowSeparator(.hidden)
            .listRowInsets(.row)
    }

    func barRow(bottom: CGFloat = Theme.gapSmall) -> some View {
        self
            .listRowBackground(Color.clear)
            .listRowSeparator(.hidden)
            .listRowInsets(EdgeInsets(top: Theme.gapSmall, leading: Theme.margin, bottom: bottom, trailing: Theme.margin))
    }

    func titleRow() -> some View {
        self
            .listRowBackground(Color.clear)
            .listRowSeparator(.hidden)
            .listRowInsets(EdgeInsets(top: Theme.gapSmall, leading: Theme.margin, bottom: Theme.gapSmall, trailing: Theme.margin))
    }

    func linkRow() -> some View {
        self
            .navigationLinkIndicatorVisibility(.hidden)
            .listRow()
    }
}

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

struct MediaCard: View {
    let imageId: String?
    let title: String
    var subtitle: String?
    var width: CGFloat?
    var circular = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            CoverView(imageId: imageId, size: width, circular: circular)
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .font(Theme.itemTitle)
                    .foregroundStyle(Theme.text)
                    .lineLimit(1)
                if let subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .font(Theme.itemSubtitle)
                        .foregroundStyle(Theme.textSecondary)
                        .lineLimit(1)
                }
            }
            .frame(maxWidth: width ?? .infinity, alignment: .leading)
        }
    }
}

struct NavigationRow: View {
    var icon: String?
    var imageId: String?
    var showsArt = false
    let title: String
    var subtitle: String?
    var circular = false
    var showsArrow = true

    var body: some View {
        HStack(spacing: Theme.gap) {
            if showsArt {
                CoverView(imageId: imageId, size: Theme.rowArt, circular: circular)
            } else if let icon {
                DIcon(name: icon, color: Theme.text)
            }
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .font(hasSubtitle ? Theme.itemTitle : Theme.body)
                    .foregroundStyle(Theme.text)
                    .lineLimit(1)
                if let subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .font(Theme.itemSubtitle)
                        .foregroundStyle(Theme.textSecondary)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: Theme.gapSmall)
            if showsArrow {
                DIcon(name: "arrow-right", color: Theme.textMuted)
            }
        }
        .frame(minHeight: showsArt ? Theme.rowArt : 44)
        .contentShape(Rectangle())
    }

    private var hasSubtitle: Bool {
        !(subtitle ?? "").isEmpty
    }
}

struct EmptyState: View {
    let icon: String
    let title: String
    var message: String?

    var body: some View {
        VStack(spacing: Theme.gapSmall) {
            DIcon(name: icon, color: Theme.textMuted, size: 32)
            Text(title).font(Theme.heading).foregroundStyle(Theme.text)
            if let message {
                Text(message)
                    .font(Theme.secondary)
                    .foregroundStyle(Theme.textSecondary)
                    .multilineTextAlignment(.center)
            }
        }
        .padding(Theme.section)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

extension View {
    func routes() -> some View {
        self
            .navigationDestination(for: AlbumInfo.self) { AlbumDetailView(album: $0) }
            .navigationDestination(for: ArtistInfo.self) { ArtistDetailView(artist: $0) }
            .navigationDestination(for: PlaylistInfo.self) { PlaylistDetailView(playlist: $0) }
            .navigationDestination(for: GenreInfo.self) { GenreDetailView(genre: $0) }
            .navigationDestination(for: LibrarySection.self) { $0.destination }
    }
}
