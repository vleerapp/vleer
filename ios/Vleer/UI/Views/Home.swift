import SwiftUI
import VleerKit

struct HomeView: View {
    @Environment(Engine.self) private var engine
    @State private var played: [RecentInfo] = []
    @State private var added: [RecentInfo] = []

    var body: some View {
        NavigationStack(path: engine.pathBinding(.home)) {
            ScrollView {
                VStack(alignment: .leading, spacing: Theme.section) {
                    VStack(spacing: Theme.gapSmall) {
                        RootTitle(title: "Home") {
                            RootBar(tab: .home) { AccountButton() }
                        }
                        .barRow
                            .padding(.horizontal, Theme.margin)
                        WelcomeArt()
                            .padding(.horizontal, Theme.margin)
                    }
                    if played.isEmpty && added.isEmpty {
                        EmptyState(
                            icon: "home",
                            title: "Nothing here yet",
                            message: "Add a music folder or a server in Settings."
                        )
                    }
                    if !played.isEmpty {
                        shelf("Recently Played", played)
                    }
                    if !added.isEmpty {
                        shelf("Recently Added", added)
                    }
                }
                .fillsViewport(played.isEmpty && added.isEmpty)
            }
            .scrollIndicators(played.isEmpty && added.isEmpty ? .hidden : .automatic)
            .screenBackground()
            .tabRoot("Home", tab: .home)
            .appMenu()
            .routes()
        }
        .task(id: engine.homeVersion + engine.libraryRefresh) {
            let core = engine.core
            played = (try? await Task.detached { try core.recentlyPlayed(limit: 12) }.value) ?? []
            added = (try? await Task.detached { try core.recentlyAdded(limit: 12) }.value) ?? []
        }
    }

    private func shelf(_ title: String, _ items: [RecentInfo]) -> some View {
        VStack(alignment: .leading, spacing: Theme.gap) {
            SectionTitle(title: title)
                .padding(.horizontal, Theme.margin)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(alignment: .top, spacing: Theme.gap) {
                    ForEach(items, id: \.id) { item in
                        card(item)
                    }
                }
                .scrollTargetLayout()
            }
            .contentMargins(.horizontal, Theme.margin, for: .scrollContent)
            .scrollTargetBehavior(.viewAligned(limitBehavior: .never))
        }
    }

    @ViewBuilder
    private func card(_ item: RecentInfo) -> some View {
        if item.isAlbum {
            NavigationLink(
                value: AlbumInfo(
                    id: item.id,
                    title: item.title,
                    artist: item.artist,
                    imageId: item.imageId,
                    year: item.year
                )
            ) {
                MediaCard(imageId: item.imageId, title: item.title, subtitle: item.artist, width: 156)
            }
            .buttonStyle(.plain)
            .menu(.album(AlbumInfo(id: item.id, title: item.title, artist: item.artist, imageId: item.imageId, year: item.year)))
        } else {
            Button {
                engine.player.start(engine.core.queueSet(songIds: [item.id], startIndex: 0))
            } label: {
                MediaCard(imageId: item.imageId, title: item.title, subtitle: item.artist, width: 156)
            }
            .buttonStyle(.plain)
            .menu(.song(SongInfo(id: item.id, title: item.title, artist: item.artist ?? "", albumId: nil, album: nil, durationMs: 0, imageId: item.imageId)))
        }
    }
}

struct WelcomeArt: View {
    private static let welcome = """
                    __
     _      _____  / /________  ____ ___  ___
    | | /| / / _ \\/ / ___/ __ \\/ __ `__ \\/ _ \\
    | |/ |/ /  __/ / /__/ /_/ / / / / / /  __/
    |__/|__/\\___/_/\\___/\\____/_/ /_/ /_/\\___/
    """
    var body: some View {
        Text(Self.welcome)
            .font(Theme.subtext)
            .foregroundStyle(Theme.accent)
            .lineLimit(6)
            .minimumScaleFactor(0.3)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}
