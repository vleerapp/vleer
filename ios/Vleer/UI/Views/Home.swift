import SwiftUI
import VleerKit

struct HomeView: View {
    @Environment(Engine.self) private var engine
    @State private var played: [RecentInfo] = []
    @State private var added: [RecentInfo] = []

    private enum PlayedEntry: Identifiable {
        case local(RecentInfo)
        case apple(CatalogItem)

        var id: String {
            switch self {
            case .local(let item): "local:\(item.id)"
            case .apple(let item): "apple:\(item.kind):\(item.id)"
            }
        }
    }

    var body: some View {
        let shelves = engine.shelves
        let applePlayed = shelves.filter { $0.title.isRecentlyPlayed }.flatMap(\.items)
        let playedKeys = Set(played.map { recentKey($0.title, $0.artist ?? "") })
        let mergedPlayed: [PlayedEntry] = played.map(PlayedEntry.local) + applePlayed
            .filter { !playedKeys.contains(recentKey($0.title, $0.credit)) }
            .map(PlayedEntry.apple)
        let otherShelves = shelves.filter { !$0.title.isRecentlyPlayed }
        let empty = mergedPlayed.isEmpty && added.isEmpty && otherShelves.isEmpty
        let playedTitle = engine.sharedApple(mergedPlayed.map { playedBadges($0) })
        let addedTitle = engine.sharedApple(added.map { recentBadges($0) })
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
                    if empty {
                        EmptyState(
                            icon: "home",
                            title: "Nothing here yet",
                            message: "Add a music folder or a server in Settings."
                        )
                    }
                    if !mergedPlayed.isEmpty {
                        shelf("Recently Played", badges: playedTitle) {
                            ForEach(mergedPlayed) { entry in
                                switch entry {
                                case .local(let item): card(item, badged: playedTitle == nil)
                                case .apple(let item): CatalogCard(item: item, width: 156, badged: playedTitle == nil)
                                }
                            }
                        }
                    }
                    if !added.isEmpty {
                        shelf("Recently Added", badges: addedTitle) {
                            ForEach(added, id: \.id) { item in
                                card(item, badged: addedTitle == nil)
                            }
                        }
                    }
                    ForEach(Array(otherShelves.enumerated()), id: \.offset) { _, catalog in
                        shelf(catalog.title, badges: engine.catalogBadges) {
                            ForEach(Array(catalog.items.enumerated()), id: \.offset) { _, item in
                                CatalogCard(item: item, width: 156, badged: false)
                            }
                        }
                    }
                }
                .fillsViewport(empty)
            }
            .scrollIndicators(empty ? .hidden : .automatic)
            .screenBackground()
            .tabRoot("Home", tab: .home)
            .appMenu()
            .routes()
        }
        .onAppear {
            guard played.isEmpty && added.isEmpty else { return }
            played = (try? engine.core.recentlyPlayed(limit: 12)) ?? []
            added = (try? engine.core.recentlyAdded(limit: 12)) ?? []
        }
        .task(id: engine.homeVersion + engine.libraryVersion) {
            let core = engine.core
            played = (try? await Task.detached { try core.recentlyPlayed(limit: 12) }.value) ?? []
            added = (try? await Task.detached { try core.recentlyAdded(limit: 12) }.value) ?? []
        }
        .task(id: engine.catalogSource?.id) {
            await engine.loadShelves()
        }
    }

    private func recentKey(_ title: String, _ artist: String) -> String {
        "\(title.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())\u{0}\(artist.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())"
    }

    private func recentBadges(_ item: RecentInfo) -> SourceBadges {
        engine.badges(item.isAlbum ? .album : .song, item.id)
    }

    private func playedBadges(_ entry: PlayedEntry) -> SourceBadges {
        switch entry {
        case .local(let item): recentBadges(item)
        case .apple: engine.catalogBadges
        }
    }

    private func shelf<Cards: View>(
        _ title: String,
        badges: SourceBadges? = nil,
        @ViewBuilder cards: () -> Cards
    ) -> some View {
        let content = cards()
        return VStack(alignment: .leading, spacing: Theme.gap) {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: Theme.gapSmall) {
                    Text(title)
                        .font(Theme.sectionTitle)
                        .foregroundStyle(Theme.text)
                        .lineLimit(1)
                        .minimumScaleFactor(0.75)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if let badges { SourceBadgeRow(sources: badges) }
                }
                VStack(alignment: .leading, spacing: Theme.gapSmall) {
                    SectionTitle(title: title)
                    if let badges { SourceBadgeRow(sources: badges) }
                }
            }
            .padding(.horizontal, Theme.margin)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(alignment: .top, spacing: Theme.gap) {
                    content
                }
                .scrollTargetLayout()
            }
            .contentMargins(.horizontal, Theme.margin, for: .scrollContent)
            .scrollTargetBehavior(.viewAligned(limitBehavior: .never))
        }
    }

    @ViewBuilder
    private func card(_ item: RecentInfo, badged: Bool) -> some View {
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
                MediaCard(imageId: item.imageId, title: item.title, subtitle: item.artist, width: 156, badges: badged ? recentBadges(item) : nil)
            }
            .buttonStyle(.plain)
            .menu(.album(AlbumInfo(id: item.id, title: item.title, artist: item.artist, imageId: item.imageId, year: item.year)))
        } else {
            Button {
                engine.player.start(engine.core.queueSet(songIds: [item.id], startIndex: 0))
            } label: {
                MediaCard(imageId: item.imageId, title: item.title, subtitle: item.artist, width: 156, badges: badged ? recentBadges(item) : nil)
            }
            .buttonStyle(.plain)
            .menu(.song(SongInfo(id: item.id, title: item.title, artist: item.artist ?? "", albumId: nil, album: nil, durationMs: 0, imageId: item.imageId)))
        }
    }
}

private extension String {
    var isRecentlyPlayed: Bool {
        [
            "recently played", "played recently", "zuletzt gehört", "kürzlich gespielt",
            "récemment écoutés", "récemment écouté", "reproduits récemment",
            "ascoltati di recente", "reproduzidos recentemente"
        ].contains(trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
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
