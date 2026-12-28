import SwiftUI
import VleerKit

struct ArtistDetailView: View {
    @Environment(Engine.self) private var engine
    let artist: ArtistInfo
    @State private var loaded: ArtistPage?
    @State private var apple: CatalogArtistPage?
    @State private var releases: ArtistReleases?
    @State private var top: [AlbumTrack] = []
    @State private var expanded: Set<String> = []
    @State private var tracks: [String: [AlbumTrack]] = [:]

    private var source: String? { engine.catalogSource?.id }

    private var page: ArtistPage {
        loaded ?? engine.page("artist:\(artist.id)", ArtistPage.load(artist.id))
    }

    private var songs: [SongInfo] { page.songs }
    private var albums: [AlbumInfo] { page.albums }

    private var stats: String {
        let songNoun = songs.count == 1 ? "song" : "songs"
        let albumNoun = albums.count == 1 ? "album" : "albums"
        return "\(songs.count) \(songNoun) · \(albums.count) \(albumNoun)"
    }

    var body: some View {
        SongCollectionView(songs: songs, showsPlayBar: false, more: .artist(artist), sortStoreKey: "artistSongs") {
            VStack(spacing: Theme.gap) {
                VStack(spacing: Theme.section) {
                    DetailHeader(
                        imageId: apple?.artwork ?? artist.imageId,
                        title: artist.name,
                        subtitle: stats,
                        circular: true,
                        badges: engine.badges(.artist, artist.id, apple: apple != nil)
                    )
                    DesktopButton(title: "Play", icon: "play", variant: .accent, height: Theme.controlLabel) {
                        engine.play(songs, startingAt: 0)
                    }
                    .frame(width: 160)
                    .disabled(songs.isEmpty)
                }
                if source == nil && !albums.isEmpty {
                    VStack(alignment: .leading, spacing: Theme.gap) {
                        let shared = engine.sharedApple(albums.map { engine.badges(.album, $0.id) })
                        SectionTitle(title: "Albums", badges: shared)
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(alignment: .top, spacing: Theme.gap) {
                                ForEach(albums) { album in
                                    NavigationLink(value: album) {
                                        MediaCard(imageId: album.imageId, title: album.title, subtitle: album.year, width: 130, badges: shared == nil ? engine.badges(.album, album.id) : nil)
                                    }
                                    .buttonStyle(.plain)
                                    .menu(.album(album))
                                }
                            }
                            .scrollTargetLayout()
                        }
                        .contentMargins(.horizontal, Theme.margin, for: .scrollContent)
                        .scrollTargetBehavior(.viewAligned(limitBehavior: .never))
                        .padding(.horizontal, -Theme.margin)
                    }
                }
            }
            .padding(.bottom, source == nil && !albums.isEmpty ? Theme.gap : 0)
        } sections: {
            if source != nil {
                catalogSections
            }
        }
        .task(id: engine.libraryVersion) {
            if loaded != nil {
                try? await Task.sleep(for: .milliseconds(1500))
            }
            guard !Task.isCancelled else { return }
            let found = await engine.refreshPage("artist:\(artist.id)", ArtistPage.load(artist.id))
            guard !Task.isCancelled, loaded != found else { return }
            loaded = found
        }
        .task(id: ArtistReleasesKey(source: source, library: engine.libraryVersion)) {
            if releases != nil {
                try? await Task.sleep(for: .milliseconds(1500))
            }
            guard !Task.isCancelled else { return }
            guard source != nil else {
                apple = nil
                releases = nil
                top = []
                return
            }
            let found = await engine.libraryArtistPage(artist.id)
            let foundReleases = await engine.artistReleases(artist.id, page: found)
            let foundTop = await engine.matched(found?.topSongs ?? [])
            guard !Task.isCancelled else { return }
            if apple != found { apple = found }
            if releases != foundReleases { releases = foundReleases }
            if top != foundTop { top = foundTop }
        }
    }

    @ViewBuilder
    private var catalogSections: some View {
        if !top.isEmpty {
            SectionTitle(title: "Top Songs")
                .barRow()
            TrackRows(tracks: top)
        }
        releaseSection("Discography", releases?.discography ?? [])
        releaseSection("Appears On", releases?.appearsOn ?? [])
        if let similar = apple?.similar, !similar.isEmpty {
            CatalogCardShelf(title: "Similar Artists", items: similar, badges: engine.catalogBadges)
                .barRow(bottom: Theme.gap)
        }
    }

    @ViewBuilder
    private func releaseSection(_ title: String, _ found: [ArtistRelease]) -> some View {
        if !found.isEmpty {
            SectionTitle(title: title)
                .barRow()
            ForEach(found) { release in
                let open = expanded.contains(release.key)
                ReleaseRow(release: release, expanded: open) {
                    if open {
                        expanded.remove(release.key)
                    } else {
                        expanded.insert(release.key)
                    }
                }
                .listRow()
                .task(id: ReleaseTracksKey(release: release, open: open, source: source, library: engine.libraryVersion)) {
                    if open {
                        await loadTracks(release)
                    }
                }
                if open {
                    if let shown = shownTracks(release) {
                        TrackRows(tracks: shown)
                    } else {
                        Text("Loading...")
                            .font(Theme.subtext)
                            .foregroundStyle(Theme.textSecondary)
                            .listRow()
                    }
                }
            }
        }
    }

    private func shownTracks(_ release: ArtistRelease) -> [AlbumTrack]? {
        if let loaded = tracks[release.key] {
            return loaded
        }
        guard release.catalog == nil else { return nil }
        return release.songs.map { AlbumTrack.owned(song: $0, onApple: false) }
    }

    private func loadTracks(_ release: ArtistRelease) async {
        if let album = release.album {
            guard let found = await engine.libraryAlbumPage(album.id),
                  let filled = await engine.filledAlbum(album.id, page: found),
                  !Task.isCancelled
            else { return }
            tracks[release.key] = filled
        } else if let item = release.catalog {
            do {
                let found = try await engine.catalogTracks(item)
                let matched = await engine.matched(found)
            if !Task.isCancelled, tracks[release.key] != matched {
                    tracks[release.key] = matched
                }
            } catch {
                if !Task.isCancelled {
                    expanded.remove(release.key)
                }
            }
        }
    }
}

private struct ArtistReleasesKey: Equatable {
    let source: String?
    let library: Int
}

private struct ReleaseTracksKey: Equatable {
    let release: ArtistRelease
    let open: Bool
    let source: String?
    let library: Int
}

struct ReleaseRow: View {
    @Environment(Engine.self) private var engine
    let release: ArtistRelease
    let expanded: Bool
    let toggle: () -> Void

    private var imageId: String? {
        release.album?.imageId ?? release.catalog?.artwork ?? release.songs.first?.imageId
    }

    private var openable: Bool {
        release.album != nil || release.catalog != nil
    }

    private var subtitle: String {
        let count: Int? = release.catalog == nil ? release.songs.count : release.catalog?.trackCount.map { Int($0) }
        let songs = count.map { "\($0) \($0 == 1 ? "song" : "songs")" }
        return [release.year, songs].compactMap { $0 }.joined(separator: " · ")
    }

    var body: some View {
        HStack(spacing: Theme.gap) {
            Button(action: play) {
                CoverView(imageId: imageId, size: Theme.rowArt)
                    .overlay {
                        DIcon(name: "play", color: Theme.text)
                    }
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Play")
            VStack(alignment: .leading, spacing: 3) {
                if openable {
                    Button(action: open) {
                        titleText
                    }
                    .buttonStyle(.plain)
                } else {
                    titleText
                }
                BadgedLine(text: subtitle, sources: release.badges)
            }
            Spacer(minLength: Theme.gapSmall)
            Button(action: toggle) {
                DIcon(name: expanded ? "arrow-down" : "arrow-right", color: Theme.textMuted)
                    .frame(width: Theme.icon + Theme.gapSmall, height: Theme.rowArt)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(expanded ? "Hide Songs" : "Show Songs")
        }
        .contentShape(Rectangle())
        .onTapGesture(perform: toggle)
        .menu(release.album.map { MenuTarget.album($0) })
    }

    private var titleText: some View {
        Text(release.title)
            .font(Theme.body)
            .foregroundStyle(Theme.text)
            .lineLimit(1)
    }

    private func play() {
        if let item = release.catalog {
            engine.playCatalog(item)
        } else if !release.songs.isEmpty {
            engine.play(release.songs, startingAt: 0)
        }
    }

    private func open() {
        if let album = release.album {
            engine.push(album)
        } else if let item = release.catalog {
            engine.openCatalog(item)
        }
    }
}

struct ArtistPage: Equatable, Sendable {
    let songs: [SongInfo]
    let albums: [AlbumInfo]

    static func load(_ id: String) -> @Sendable (VleerCore) -> ArtistPage {
        { core in
            ArtistPage(
                songs: (try? core.artistSongs(artistId: id)) ?? [],
                albums: (try? core.artistAlbums(artistId: id, appearsOn: false)) ?? []
            )
        }
    }
}

struct CatalogArtistView: View {
    @Environment(Engine.self) private var engine
    let item: CatalogItem
    let page: CatalogArtistPage?
    let status: String?
    @State private var top: [AlbumTrack] = []

    private var albums: [CatalogItem] { page?.releases ?? [] }

    var body: some View {
        ScrollView {
            VStack(spacing: Theme.section) {
                DetailHeader(
                    imageId: item.artwork ?? page?.artwork,
                    title: item.title,
                    subtitle: status ?? "\(albums.count) \(albums.count == 1 ? "album" : "albums")",
                    circular: true,
                    badges: engine.catalogBadges
                )
                if !top.isEmpty {
                    VStack(alignment: .leading, spacing: Theme.gap) {
                        SectionTitle(title: "Top Songs")
                        LazyVStack(spacing: 0) {
                            TrackRows(tracks: top)
                        }
                    }
                }
                if !albums.isEmpty {
                    VStack(alignment: .leading, spacing: Theme.gap) {
                        SectionTitle(title: "Discography", badges: engine.catalogBadges)
                        LazyVGrid(columns: Theme.gridColumns, spacing: Theme.gap) {
                            ForEach(Array(albums.enumerated()), id: \.offset) { _, album in
                                NavigationLink(value: album) {
                                    MediaCard(
                                        imageId: album.artwork,
                                        title: album.title,
                                        subtitle: subtitle(album)
                                    )
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }
                }
                if let appearsOn = page?.appearsOn, !appearsOn.isEmpty {
                    CatalogCardShelf(title: "Appears On", items: appearsOn, badges: engine.catalogBadges)
                }
                if let similar = page?.similar, !similar.isEmpty {
                    CatalogCardShelf(title: "Similar Artists", items: similar, badges: engine.catalogBadges)
                }
            }
            .padding(.horizontal, Theme.margin)
            .padding(.bottom, Theme.gap)
        }
        .screenBackground()
        .navigationBarTitleDisplayMode(.inline)
        .task(id: CatalogRowsKey(items: page?.topSongs ?? [], library: engine.libraryVersion)) {
            let matched = await engine.matched(page?.topSongs ?? [])
            if !Task.isCancelled, top != matched {
                top = matched
            }
        }
    }

    private func subtitle(_ album: CatalogItem) -> String {
        let count = album.trackCount.map { "\($0) \($0 == 1 ? "song" : "songs")" }
        return [album.year, count].compactMap { $0 }.joined(separator: " · ")
    }
}
